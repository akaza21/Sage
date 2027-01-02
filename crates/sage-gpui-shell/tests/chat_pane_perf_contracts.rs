//! Black-box performance & memory contract tests for ChatPane (`#1391`, `#1419`, `#1420`, `#1421`, `#1422`, `#1385`).
//!
//! Contracts locked in:
//! 1. `UnifiedImageBudget` accounts for decoded RGBA8 texture bytes, rejects >8192px headers before
//!    pixel decode, preserves animated GIFs, isolates `HostId`s, supersedes stale disk versions,
//!    preserves split panes, and cleans up `in_flight_jobs` via `cancel_pending_job` on chat switch.
//! 2. `TranscriptPrepCache` invalidates safely on 6-page sliding-window shifts (no OOB panic via
//!    `earlier_turns.revision`) and reuses settled turn prefixes incrementally (`O(1)` turns prepared
//!    per streaming token) without synchronous SQLite I/O.
//! 3. `UnmountedFindParseCache` enforces intra-pass LRU eviction under both entry and byte caps,
//!    reports bounded `find_parse_memory_stat`, and `ActiveSelectionScope::release_scope` leaves 0
//!    entries behind.
//! 4. `ShimmerClock` and `AgeClock` tick independently of unrelated views and stop when inactive/covered.

mod chat_turns;
mod project_with_chat;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use gpui::{AppContext as _, Image, ImageFormat};
use sage_acp_protocol::contract::{EntityRevision, SageChatId};
use sage_acp_protocol::intent::PageCursor;
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{ItemContent, TextRole};
use sage_domain::resource::ResourceRef;
use sage_gpui_chat::agent::image_budget::{
    ImageCacheKey, ImageOwner, MAX_UNIFIED_IMAGE_DECODED_BYTES, THUMB_MAX_EDGE_PX,
    UnifiedImageBudget, downscale_thumbnail_image, estimate_decoded_rgba_bytes,
    image_cache_memory_stat,
};
use sage_gpui_chat::agent::selectable_md::{ActiveSelectionScope, ChatScopeSlot, SelectionScope};
use sage_gpui_chat::agent::{
    AgeClock, EarlierTurnsState, FindMatch, MAX_EARLIER_WINDOW_PAGES, MAX_FIND_PARSE_BYTES,
    MAX_FIND_PARSE_CACHE, MAX_OFFSCREEN_MARKDOWN_BYTES, MAX_OFFSCREEN_MARKDOWN_TURNS, ShimmerClock,
    TranscriptPrepCache, UnmountedFindParseCache, UnreadItem, find_parse_memory_stat,
    markdown_offscreen_memory_stat,
};
use sage_gpui_core::state::WorkbenchState;
use sage_host_protocol::id::{HostId, HostInstanceId};

use chat_turns::{loaded, turn};
use project_with_chat::ProjectWithChat;

fn make_png(w: u32, h: u32, shade: u8) -> Vec<u8> {
    let pixels = vec![shade; (w as usize) * (h as usize) * 4];
    sage_workbench_store::encode_bgra_png(w, h, &pixels).expect("encode test png")
}

fn make_oversized_png_header(w: u32, h: u32) -> Vec<u8> {
    let mut b = Vec::from(&b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"[..]);
    b.extend_from_slice(&w.to_be_bytes());
    b.extend_from_slice(&h.to_be_bytes());
    b.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    b
}

fn make_animated_gif(w: u16, h: u16) -> Vec<u8> {
    let mut b = Vec::from(&b"GIF89a"[..]);
    b.extend_from_slice(&w.to_le_bytes());
    b.extend_from_slice(&h.to_le_bytes());
    b.extend_from_slice(&[0x80, 0x00, 0x00, 0, 0, 0, 255, 255, 255]);
    for _ in 0..2 {
        b.extend_from_slice(&[0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 0x01, 0x00]);
    }
    b.push(0x3B);
    b
}

#[test]
fn unified_image_budget_accounts_decoded_rgba_isolates_hosts_and_preserves_split_panes() {
    let large_png = make_png(800, 600, 128);
    let expected_rgba = 800 * 600 * 4;
    assert_eq!(estimate_decoded_rgba_bytes(&large_png), expected_rgba);
    assert!(expected_rgba > large_png.len() * 10);

    // #1391: >8192px header rejected before pixel decode; animated GIF preserved without flattening.
    assert!(
        downscale_thumbnail_image(ImageFormat::Png, make_oversized_png_header(12000, 12000))
            .is_none(),
        "images wider than 8192px must be rejected before decode"
    );
    let anim_gif = make_animated_gif(600, 600);
    let kept_gif = downscale_thumbnail_image(ImageFormat::Gif, anim_gif.clone()).unwrap();
    assert_eq!(kept_gif.format(), ImageFormat::Gif);
    assert_eq!(kept_gif.bytes(), anim_gif.as_slice());

    // Off-thread thumbnail downscaling shrinks >384px static images to <=384px edge.
    let thumb = downscale_thumbnail_image(ImageFormat::Png, large_png).unwrap();
    let thumb_rgba = estimate_decoded_rgba_bytes(thumb.bytes());
    let max_thumb_rgba = (THUMB_MAX_EDGE_PX as usize) * (THUMB_MAX_EDGE_PX as usize) * 4;
    assert!(thumb_rgba <= max_thumb_rgba);

    // Two-pane ownership + host isolation + pending cancel + strict byte-cap LRU eviction.
    let mut budget = UnifiedImageBudget::default();
    let small_a = Arc::new(Image::from_bytes(ImageFormat::Png, make_png(64, 64, 20)));
    let small_b = Arc::new(Image::from_bytes(ImageFormat::Png, make_png(64, 64, 90)));
    let small_c = Arc::new(Image::from_bytes(ImageFormat::Png, make_png(64, 64, 200)));
    let owner_p = ImageOwner {
        scope: SelectionScope::ChatPane(ChatScopeSlot::Primary),
        chat_id: "chat-a".into(),
    };
    let owner_s = ImageOwner {
        scope: SelectionScope::ChatPane(ChatScopeSlot::Secondary),
        chat_id: "chat-b".into(),
    };
    let res = ResourceRef {
        root_id: "root-1".into(),
        relative_path: "shots/diagram.png".into(),
    };
    let host_remote = HostId::Remote(HostInstanceId::new());
    let key_local = ImageCacheKey::for_workspace(HostId::Local, "p1", res.clone(), Some((1, None)));
    let key_remote = ImageCacheKey::for_workspace(host_remote, "p1", res.clone(), Some((1, None)));

    // Pending reservation + cancel on chat switch must return in_flight_jobs to 0 and drop entry.
    let cancel_key = ImageCacheKey::for_data_url("pending-drop", "data:image/png;base64,BBBB");
    assert!(budget.mark_pending(cancel_key.clone(), owner_p.clone()));
    assert_eq!(budget.snapshot().in_flight_jobs, 1);
    assert!(budget.total_bytes() > 0);
    let _ = budget.cancel_pending_job(&cancel_key, &owner_p);
    assert_eq!(budget.snapshot().in_flight_jobs, 0);
    assert_eq!(budget.snapshot().entry_count, 0);
    assert_eq!(budget.total_bytes(), 0);

    assert!(
        budget
            .insert_decoded(
                key_local.clone(),
                owner_p.clone(),
                Some(small_a),
                MAX_UNIFIED_IMAGE_DECODED_BYTES,
            )
            .is_empty()
    );
    assert!(
        budget
            .insert_decoded(
                key_remote.clone(),
                owner_s.clone(),
                Some(small_b),
                MAX_UNIFIED_IMAGE_DECODED_BYTES,
            )
            .is_empty()
    );
    assert_eq!(budget.snapshot().entry_count, 2);

    let dropped_primary = budget.release_scope(
        SelectionScope::ChatPane(ChatScopeSlot::Primary),
        Some("chat-c"),
    );
    assert_eq!(dropped_primary.len(), 1);
    assert!(budget.lookup(&key_local, &owner_p).is_none());
    assert!(budget.lookup(&key_remote, &owner_s).flatten().is_some());

    let key_remote_v2 = ImageCacheKey::for_workspace(host_remote, "p1", res, Some((2, None)));
    let superseded = budget.insert_decoded(
        key_remote_v2,
        owner_s.clone(),
        Some(small_c.clone()),
        MAX_UNIFIED_IMAGE_DECODED_BYTES,
    );
    assert_eq!(superseded.len(), 1);
    assert_eq!(budget.snapshot().entry_count, 1);

    let tight_cap = 20_000;
    let key_extra = ImageCacheKey::for_data_url("item-extra", "data:image/png;base64,AAAA");
    let evicted = budget.insert_decoded(key_extra, owner_s, Some(small_c), tight_cap);
    assert!(!evicted.is_empty());
    assert!(budget.total_bytes() <= tight_cap);
}

#[test]
fn transcript_prep_cache_sliding_window_and_streaming_prefix_contracts() {
    let fixture = ProjectWithChat::new();
    assert!(fixture.folder.path().exists());
    let state = WorkbenchState::new(fixture.runtime.clone());
    let base_page = fixture
        .runtime
        .load_chat_page(&fixture.project.id, &fixture.chat)
        .expect("load base page");

    let make_turn = |ordinal: u64, rev: u64, text: &str, state: TurnState| {
        let mut t = turn(
            &base_page,
            ordinal,
            state,
            vec![(
                None,
                ItemContent::Text {
                    role: TextRole::Assistant,
                    text: sage_acp_protocol::contract::SafeText::new("text", text).unwrap(),
                    phase: None,
                },
            )],
        );
        t.revision = EntityRevision::new(rev).unwrap();
        t
    };

    // #1420 (1): 6-page sliding window shift keeps pages.len() == MAX_EARLIER_WINDOW_PAGES while
    // changing chronological turn count; cache must invalidate via earlier_turns.revision (no OOB).
    let mut cache = TranscriptPrepCache::default();
    let mut earlier = EarlierTurnsState::default();
    let newest_loaded = loaded(
        base_page.clone(),
        vec![make_turn(100, 1, "latest", TurnState::Completed)],
    );
    for page_idx in 0..(MAX_EARLIER_WINDOW_PAGES + 2) {
        let mut p = base_page.clone();
        let count = if page_idx == MAX_EARLIER_WINDOW_PAGES + 1 {
            3
        } else {
            1
        };
        let turns: Vec<_> = (0..count)
            .map(|k| {
                make_turn(
                    (page_idx * 10 + k + 1) as u64,
                    1,
                    "older",
                    TurnState::Completed,
                )
            })
            .collect();
        let lc = loaded(p.clone(), turns);
        p = (*lc.page).clone();
        earlier.push_older_page(
            PageCursor::new("cursor", format!("cur-{page_idx}")).unwrap(),
            p,
            (*lc.view).clone(),
            true,
        );
        let chrono = earlier.chronological_turns(&newest_loaded);
        let summary =
            cache.prepare_summary(&fixture.chat, &newest_loaded, &earlier, &state, &chrono);
        assert_eq!(summary.turn_count, chrono.len());
    }
    assert_eq!(earlier.pages.len(), MAX_EARLIER_WINDOW_PAGES);

    // #1420 (2): Streaming tokens on the final turn of a 20-turn page reuse settled prefix O(1).
    let mut stream_cache = TranscriptPrepCache::default();
    let empty_earlier = EarlierTurnsState::default();
    let settled: Vec<_> = (1..=19)
        .rev()
        .map(|ord| make_turn(ord, 1, "settled answer", TurnState::Completed))
        .collect();
    let mut initial_turns = vec![make_turn(20, 1, "token-0", TurnState::Running)];
    initial_turns.extend(settled.clone());
    let mut page_with_fork = base_page.clone();
    page_with_fork.forked_from = Some(SageChatId::parse("missing-parent-chat").unwrap());
    let chat0 = loaded(page_with_fork.clone(), initial_turns);
    let chrono0 = empty_earlier.chronological_turns(&chat0);
    let sum0 =
        stream_cache.prepare_summary(&fixture.chat, &chat0, &empty_earlier, &state, &chrono0);
    assert_eq!(sum0.turn_count, 20);
    assert!(!sum0.parent_chat_exists);
    let c0 = stream_cache.counters();
    assert_eq!(c0.full_builds, 1);
    assert_eq!(c0.turns_prepared, 20);

    for tok in 2..=15u64 {
        let mut turns = vec![make_turn(
            20,
            tok,
            &format!("token-{tok}"),
            TurnState::Running,
        )];
        turns.extend(settled.clone());
        let chat_n = loaded(page_with_fork.clone(), turns);
        let chrono_n = empty_earlier.chronological_turns(&chat_n);
        let sum =
            stream_cache.prepare_summary(&fixture.chat, &chat_n, &empty_earlier, &state, &chrono_n);
        assert_eq!(sum.turn_count, 20);
    }
    let c1 = stream_cache.counters();
    assert_eq!(c1.full_builds, 1);
    assert_eq!(c1.incremental_builds, 14);
    assert_eq!(
        c1.turns_prepared,
        20 + 14,
        "each streaming token must prepare only 1 changed turn, not all 20"
    );

    // #1419: malformed range and pre-cancelled media read fail closed immediately.
    assert!(
        fixture
            .runtime
            .read_artifact_blob_range(&fixture.project.id, &"0".repeat(64), "png", 0, 0)
            .is_err()
    );
    let cancelled = AtomicBool::new(true);
    assert!(
        fixture
            .runtime
            .read_artifact_blob_all_cancellable(
                &fixture.project.id,
                &"0".repeat(64),
                "png",
                &cancelled
            )
            .is_err()
    );
}

#[gpui::test]
fn find_parse_cache_lru_scope_release_and_clock_isolation_contracts(cx: &mut gpui::TestAppContext) {
    let clocks = cx.update(|cx| {
        // #1385 / #1421 memory stats.
        let img_stat = image_cache_memory_stat(cx);
        assert_eq!(img_stat.owner_key, "agent.image_cache");
        assert_eq!(
            img_stat.cap_bytes,
            Some(MAX_UNIFIED_IMAGE_DECODED_BYTES as u64)
        );
        let md_stat = markdown_offscreen_memory_stat(cx);
        assert_eq!(md_stat.owner_key, "agent.markdown_offscreen");
        assert_eq!(md_stat.cap_bytes, Some(MAX_OFFSCREEN_MARKDOWN_BYTES as u64));
        assert_eq!(md_stat.cap_count, Some(MAX_OFFSCREEN_MARKDOWN_TURNS));

        // #1421: UnmountedFindParseCache intra-pass LRU evicts oldest items so trailing items fit.
        let scope = SelectionScope::ChatPane(ChatScopeSlot::Secondary);
        let mut parsed = UnmountedFindParseCache::default();
        let total = MAX_FIND_PARSE_CACHE + 12;
        for idx in 0..total {
            let item = UnreadItem {
                at: FindMatch {
                    turn_idx: idx,
                    item_idx: idx,
                    seg_idx: 0,
                    occurrence_in_item: 0,
                    is_user_prompt: false,
                },
                id: format!("item-{idx}"),
                revision: 1,
                text: format!("Paragraph {idx} containing needle token."),
            };
            let hits = parsed.find_in(item, "needle", scope, cx);
            assert_eq!(hits.len(), 1);
            assert!(parsed.len() <= MAX_FIND_PARSE_CACHE);
            assert!(parsed.total_bytes() <= MAX_FIND_PARSE_BYTES);
        }
        assert!(
            parsed.contains_item(&format!("item-{}", total - 1)),
            "intra-pass LRU must retain newest items instead of refusing all inserts after cap"
        );
        assert!(!parsed.contains_item("item-0"));
        let fp_stat = find_parse_memory_stat(cx);
        assert_eq!(fp_stat.owner_key, "agent.find_parse_cache");
        assert_eq!(fp_stat.live_count, MAX_FIND_PARSE_CACHE);
        assert_eq!(fp_stat.active_subscriptions, 0);
        assert!(fp_stat.live_bytes > 0 && fp_stat.live_bytes <= MAX_FIND_PARSE_BYTES as u64);

        parsed.clear_scope(scope, cx);
        let cleared_stat = find_parse_memory_stat(cx);
        assert_eq!(cleared_stat.live_count, 0);
        assert_eq!(cleared_stat.live_bytes, 0);

        // #1421: ActiveSelectionScope::release_scope drops all entries for the released pane.
        ActiveSelectionScope::release_scope(scope, cx);
        assert_eq!(ActiveSelectionScope::scope_entry_counts(scope, cx), (0, 0));

        // #1422: ShimmerClock and AgeClock notify only direct subscribers and stop when inactive.
        let (shimmer, age, shimmer_hits, age_hits, _subs) = {
            let shimmer = cx.new(|_| ShimmerClock::new());
            let age = cx.new(|_| AgeClock::new());
            let shimmer_hits = Arc::new(AtomicU64::new(0));
            let age_hits = Arc::new(AtomicU64::new(0));
            let sh = Arc::clone(&shimmer_hits);
            let ah = Arc::clone(&age_hits);
            let s_sub = cx.observe(&shimmer, move |_, _| {
                sh.fetch_add(1, Ordering::Relaxed);
            });
            let a_sub = cx.observe(&age, move |_, _| {
                ah.fetch_add(1, Ordering::Relaxed);
            });
            shimmer.update(cx, |c, cx| c.sync(true, cx));
            age.update(cx, |c, cx| c.sync(true, cx));
            (shimmer, age, shimmer_hits, age_hits, (s_sub, a_sub))
        };
        shimmer.update(cx, |c, cx| c.tick_now(cx));
        (shimmer, age, shimmer_hits, age_hits, _subs)
    });
    let (shimmer, age, shimmer_hits, age_hits, _subs) = clocks;
    cx.run_until_parked();
    cx.update(|cx| {
        shimmer.update(cx, |c, cx| c.tick_now(cx));
        age.update(cx, |c, cx| c.tick_now(cx));
    });
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(shimmer.read(cx).tick_count(), 2);
        assert_eq!(age.read(cx).tick_count(), 1);
        assert!(shimmer_hits.load(Ordering::Relaxed) >= 2);
        assert!(age_hits.load(Ordering::Relaxed) >= 1);

        // When hidden/covered, sync(false) stops both clocks and further tick_now is a no-op.
        shimmer.update(cx, |c, cx| {
            c.sync(false, cx);
            c.tick_now(cx);
        });
        age.update(cx, |c, cx| {
            c.sync(false, cx);
            c.tick_now(cx);
        });
        assert!(!shimmer.read(cx).is_active());
        assert!(!age.read(cx).is_active());
        assert_eq!(shimmer.read(cx).tick_count(), 2);
        assert_eq!(age.read(cx).tick_count(), 1);
    });
}
