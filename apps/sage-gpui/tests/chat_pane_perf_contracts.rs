//! Black-box contract tests for Unified 2-pane Image Budget and Offscreen Markdown Budget
//! (`#1391`, `#1421`, `#1385`).
//!
//! Contracts locked in:
//! 1. `UnifiedImageBudget` accounts for decoded RGBA8 texture bytes (not just compressed bytes),
//!    downscales >384px images off-thread, isolates identical relative paths across distinct
//!    `HostId`s, supersedes stale disk versions, preserves Secondary split-pane entries when
//!    Primary switches chats, and enforces strict LRU eviction under `cap_bytes`.
//! 2. `image_cache_memory_stat` and `markdown_offscreen_memory_stat` expose bounded
//!    `OwnerMemoryStat` records for `#1385` soak telemetry.

use std::sync::Arc;

use gpui::{Image, ImageFormat};
use sage_domain::resource::ResourceRef;
use sage_gpui::agent::image_budget::{
    ImageCacheKey, ImageOwner, MAX_UNIFIED_IMAGE_DECODED_BYTES, THUMB_MAX_EDGE_PX,
    UnifiedImageBudget, downscale_thumbnail_image, estimate_decoded_rgba_bytes,
    image_cache_memory_stat,
};
use sage_gpui::agent::selectable_md::{ChatScopeSlot, SelectionScope};
use sage_gpui::agent::{
    MAX_OFFSCREEN_MARKDOWN_BYTES, MAX_OFFSCREEN_MARKDOWN_TURNS, markdown_offscreen_memory_stat,
};
use sage_host_protocol::id::{HostId, HostInstanceId};

fn make_png(w: u32, h: u32, shade: u8) -> Vec<u8> {
    let pixels = vec![shade; (w as usize) * (h as usize) * 4];
    sage_workbench_store::encode_bgra_png(w, h, &pixels).expect("encode test png")
}

#[test]
fn unified_image_budget_accounts_decoded_rgba_isolates_hosts_and_preserves_split_panes() {
    let large_png = make_png(800, 600, 128);
    let expected_rgba = 800 * 600 * 4;
    assert_eq!(estimate_decoded_rgba_bytes(&large_png), expected_rgba);
    assert!(
        expected_rgba > large_png.len() * 10,
        "decoded RGBA8 footprint must dominate compressed PNG size"
    );

    // Off-thread thumbnail downscaling shrinks >384px images to <=384px edge.
    let thumb = downscale_thumbnail_image(ImageFormat::Png, large_png.clone()).unwrap();
    let thumb_rgba = estimate_decoded_rgba_bytes(thumb.bytes());
    let max_thumb_rgba = (THUMB_MAX_EDGE_PX as usize) * (THUMB_MAX_EDGE_PX as usize) * 4;
    assert!(
        thumb_rgba <= max_thumb_rgba,
        "thumbnail decoded bytes {thumb_rgba} must fit within {THUMB_MAX_EDGE_PX}px cap"
    );

    // Two-pane ownership + host isolation + strict byte-cap LRU eviction.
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
    // Distinct HostIds with identical relative paths must stay separate.
    assert_eq!(budget.snapshot().entry_count, 2);

    // Primary pane switching chats releases ONLY Primary's entries, leaving Secondary intact.
    let dropped_primary = budget.release_scope(
        SelectionScope::ChatPane(ChatScopeSlot::Primary),
        Some("chat-c"),
    );
    assert_eq!(dropped_primary.len(), 1);
    assert!(budget.lookup(&key_local, &owner_p).is_none());
    assert!(budget.lookup(&key_remote, &owner_s).flatten().is_some());

    // Newer disk version of the same (host, project, resource) supersedes the stale entry.
    let key_remote_v2 = ImageCacheKey::for_workspace(host_remote, "p1", res, Some((2, None)));
    let superseded = budget.insert_decoded(
        key_remote_v2.clone(),
        owner_s.clone(),
        Some(small_c.clone()),
        MAX_UNIFIED_IMAGE_DECODED_BYTES,
    );
    assert_eq!(superseded.len(), 1);
    assert_eq!(budget.snapshot().entry_count, 1);

    // Tight byte cap forces LRU eviction and returns evicted Image handles for GPU removal.
    let tight_cap = 20_000;
    let key_extra = ImageCacheKey::for_data_url("item-extra", "data:image/png;base64,AAAA");
    let evicted = budget.insert_decoded(key_extra, owner_s, Some(small_c), tight_cap);
    assert!(!evicted.is_empty());
    assert!(budget.total_bytes() <= tight_cap);
}

#[gpui::test]
fn memory_stat_hooks_report_bounded_owner_records(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        let img_stat = image_cache_memory_stat(cx);
        assert_eq!(img_stat.owner_key, "agent.image_cache");
        assert_eq!(img_stat.live_bytes, 0);
        assert_eq!(
            img_stat.cap_bytes,
            Some(MAX_UNIFIED_IMAGE_DECODED_BYTES as u64)
        );

        let md_stat = markdown_offscreen_memory_stat(cx);
        assert_eq!(md_stat.owner_key, "agent.markdown_offscreen");
        assert_eq!(md_stat.live_bytes, 0);
        assert_eq!(md_stat.cap_bytes, Some(MAX_OFFSCREEN_MARKDOWN_BYTES as u64));
        assert_eq!(md_stat.cap_count, Some(MAX_OFFSCREEN_MARKDOWN_TURNS));
    });
}
