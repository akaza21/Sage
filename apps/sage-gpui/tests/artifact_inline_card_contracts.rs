//! Black-box contracts for `ARTIFACT-INLINE-CARD-1`:
//! 1. Cross-harness card extraction, all 10 kinds (incl. `widget`), HTML-only hashing, A9 version
//!    honesty, `ToolFamily::Artifact` non-grouping, and collapsed-turn `artifact_id` deduplication.
//! 2. Real GPUI rendered card click-to-focus (exact older artifact ID), collapsed-turn dedupe
//!    without duplication on expand, and non-active split-pane click routing (`A3`, `A4`).
//! 3. Bounded `HtmlThumbCache` LRU (`8` entries, `256 KiB`/entry, `1.5 MiB` total), invalidation,
//!    chat purge, sandbox-only JPEG retention (`retain_jpeg == false` -> `None`), and boot-only
//!    placeholder gating (`A1`).

use std::fs;
use std::sync::Arc;

use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext, px};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, RuntimeEpoch, SafeText, SageAgentSessionId, SageChatId, SageItemId,
    SageProjectId, SageTurnId,
};
use sage_acp_protocol::lifecycle::{ItemLifecycle, ToolState, TurnState};
use sage_acp_store::{
    ItemContent, ItemOrigin, ItemProjection, TextRole, ToolPresentation, TurnProjection,
};
use sage_core::artifacts::{ArtifactKind, CreateArtifactInput};
use sage_domain::chat::{AgentChatSplit, WorkbenchWindowMode as Mode};
use sage_gpui::agent::artifact_card::{
    ArtifactCardStatus as St, build_artifact_card_meta_map, collect_turn_artifact_cards,
    extract_artifact_card_model, normalize_artifact_kind,
};
use sage_gpui::agent::artifact_surface::{
    ArtifactOrigin, ChatArtifact, artifact_kind_icon, hash_artifact_text,
};
use sage_gpui::agent::transcript_format::{ToolFamily, group_tool_runs, tool_family};
use sage_gpui::browser::{MAX_SANDBOX_RETAINED_JPEG_BYTES, retain_sandbox_frame_jpeg};
use sage_gpui::mermaid::viewers::{
    HtmlThumbCache, HtmlThumbKey, MAX_HTML_THUMB_ENTRIES, MAX_HTML_THUMB_ENTRY_BYTES,
    MAX_HTML_THUMB_TOTAL_BYTES, should_show_boot_placeholder,
};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{LoadedChat, RightPaneLens, WorkbenchState};
use sage_ui_model::ChatViewModelCache;
use sage_workbench_store::ToolTurnDisplay;

fn st<const N: usize>(s: &str) -> SafeText<N> {
    SafeText::new("t", s).unwrap()
}

fn opt<const N: usize>(s: &str) -> Option<SafeText<N>> {
    (!s.is_empty()).then(|| st(s))
}

fn item_with(id: &str, state: ToolState, content: ItemContent) -> ItemProjection {
    ItemProjection {
        id: SageItemId::parse(id).unwrap(),
        project_id: SageProjectId::parse("p-1").unwrap(),
        chat_id: SageChatId::parse("c-1").unwrap(),
        session_id: SageAgentSessionId::parse("s-1").unwrap(),
        turn_id: SageTurnId::parse("t-1").unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        ordinal: 1,
        origin: ItemOrigin::Primary,
        activity_id: None,
        lifecycle: ItemLifecycle::Completed,
        tool_state: Some(state),
        created_at: 1,
        updated_at: 2,
        terminal_at: Some(2),
        revision: EntityRevision::new(1).unwrap(),
        content,
    }
}

fn mcp_it(id: &str, tool: &str, inp: &str, out: &str, s: ToolState) -> ItemProjection {
    let presentation = ToolPresentation::Mcp {
        label: st(tool),
        server_label: st("sage-artifacts"),
        tool_label: st(tool),
        display_title: tool.starts_with("MCP ").then(|| st(tool)),
        progress: None,
        read_only: false,
    };
    item_with(
        id,
        s,
        ItemContent::ToolCall {
            presentation,
            input_summary: opt(inp),
            output_summary: opt(out),
        },
    )
}

fn mk_art(id: &str, title: &str, kind: &'static str, body: &str, v: u32) -> ChatArtifact {
    ChatArtifact {
        id: id.into(),
        title: title.into(),
        kind,
        lang: kind.to_ascii_lowercase(),
        markdown: body.into(),
        version: v,
        version_count: v,
        summary: None,
        from_db: true,
        origin: ArtifactOrigin::Db,
        origin_turn: None,
        origin_anchor: None,
    }
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..4 {
        vcx.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
        vcx.run_until_parked();
    }
}

fn loaded_chat(
    rt: &BackendRuntime,
    pid: &str,
    cid: &str,
    items: Vec<ItemProjection>,
) -> LoadedChat {
    let mut page = rt.load_chat_page(pid, cid).unwrap();
    let empty_a = BoundedVec::new("a", Vec::new()).unwrap();
    let empty_b = BoundedVec::new("b", Vec::new()).unwrap();
    let turn = TurnProjection {
        conversation_target: true,
        attached_context: Vec::new(),
        session_action: None,
        command: None,
        id: SageTurnId::parse("t-1").unwrap(),
        session_id: SageAgentSessionId::parse("s-1").unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        ordinal: 1,
        state: TurnState::Completed,
        revision: EntityRevision::new(1).unwrap(),
        created_at: 1,
        updated_at: 2,
        terminal_at: Some(2),
        usage: None,
        terminal_reason: None,
        items: BoundedVec::new("items", items).unwrap(),
        activities: empty_a,
        browser_operations: empty_b,
        browser_operations_collapsed: 0,
        session_activities: Vec::new(),
    };
    page.turns = BoundedVec::new("turns", vec![turn]).unwrap();
    let mut cache = ChatViewModelCache::new();
    let view = cache.apply_page(&page).clone();
    LoadedChat { page, cache, view }
}

#[test]
fn cross_harness_artifact_card_extraction_kinds_grouping_and_dedupe_contracts() {
    let html = "<!doctype html><h1>v5</h1>";
    let cat = build_artifact_card_meta_map(&[
        mk_art("dash", "Live Dashboard", "HTML", html, 5),
        mk_art("doc", "Design Doc", "Markdown", "# Body", 3),
    ]);
    assert_eq!(
        cat["dash"].html_content_hash,
        Some(hash_artifact_text(html))
    );
    assert_eq!(cat["doc"].html_content_hash, None);

    let c1 = mcp_it(
        "i1",
        "mcp__sage-artifacts__sage_create_artifact",
        r#"{"id":"dash","title":"Dash","kind":"html","content":"<h1>v1"#,
        r#"{"id":"dash","title":"Dash","kind":"html","version":1}"#,
        ToolState::Completed,
    );
    let nv = mcp_it(
        "i1b",
        "mcp__sage-artifacts__sage_create_artifact",
        r#"{"id":"dash","title":"Dash","kind":"html"}"#,
        "",
        ToolState::Completed,
    );
    let cx = mcp_it(
        "i2",
        "sage-artifacts/sage_update_artifact",
        r#"{"id":"dash","content":"<h1>v2</h1>"}"#,
        r#"{"artifact_id":"dash","title":"Dash","kind":"html","version":2}"#,
        ToolState::Completed,
    );
    let acp = mcp_it(
        "i3",
        "MCP Tool sage_patch_artifact",
        r#"{"id":"spec","title":"Spec","kind":"markdown"}"#,
        "",
        ToolState::InProgress,
    );
    let pi = item_with(
        "i4",
        ToolState::Completed,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Other {
                label: st("sage_create_artifact"),
                raw_kind: None,
            },
            input_summary: opt(r#"{"id":"w1","title":"KPI Grid","kind":"widget"}"#),
            output_summary: opt(r#"{"id":"w1","title":"KPI Grid","kind":"widget","version":1}"#),
        },
    );
    let fail = mcp_it(
        "i5",
        "sage_create_artifact",
        r#"{"title":"Broken","kind":"code"}"#,
        "",
        ToolState::Failed,
    );
    let ro1 = mcp_it(
        "i6",
        "mcp__sage-artifacts__sage_list_artifacts",
        "",
        r#"{"artifacts":[]}"#,
        ToolState::Completed,
    );
    let ro2 = mcp_it(
        "i7",
        "sage-artifacts/sage_read_artifact",
        r#"{"id":"dash"}"#,
        "",
        ToolState::Completed,
    );

    let cases = [
        (&c1, "HTML · v1", St::Completed, true),
        (&nv, "HTML", St::Completed, true),
        (&cx, "HTML · Updated to v2", St::Completed, true),
        (&acp, "Updating…", St::Updating, true),
        (&pi, "Widget · v1", St::Completed, true),
        (&fail, "Failed", St::Failed, false),
    ];
    for (it, sub, st_v, click) in cases {
        let m = extract_artifact_card_model(it, &cat).unwrap();
        assert_eq!(
            (m.subtitle().as_str(), m.status, m.clickable),
            (sub, st_v, click)
        );
    }
    let mc = extract_artifact_card_model(&c1, &cat).unwrap();
    assert_eq!(
        (mc.title.as_str(), mc.content_hash),
        ("Live Dashboard", Some(hash_artifact_text(html)))
    );
    for ro in [&ro1, &ro2] {
        assert!(extract_artifact_card_model(ro, &cat).is_none());
        let ItemContent::ToolCall { presentation, .. } = &ro.content else {
            unreachable!()
        };
        assert_eq!(tool_family(presentation), ToolFamily::Mcp);
    }
    let kinds = [
        ("markdown", "Markdown", AssetIcon::FileText),
        ("code", "Code", AssetIcon::Terminal),
        ("mermaid", "Mermaid", AssetIcon::Layers),
        ("svg", "SVG", AssetIcon::Layers),
        ("html", "HTML", AssetIcon::Globe),
        ("csv", "CSV", AssetIcon::LayoutGrid),
        ("image", "Image", AssetIcon::Images),
        ("audio", "Audio", AssetIcon::Volume2),
        ("video", "Video", AssetIcon::Images),
        ("widget", "Widget", AssetIcon::LayoutGrid),
        ("Widget", "Widget", AssetIcon::LayoutGrid),
    ];
    for (raw, want_k, want_i) in kinds {
        assert_eq!(
            (normalize_artifact_kind(raw), artifact_kind_icon(raw, "")),
            (want_k, want_i)
        );
    }
    let grp: Vec<_> = group_tool_runs(&[&c1, &cx, &ro1, &ro2])
        .into_iter()
        .map(|g| (g.family, g.items.len()))
        .collect();
    assert_eq!(
        grp,
        vec![
            (ToolFamily::Artifact, 1),
            (ToolFamily::Artifact, 1),
            (ToolFamily::Mcp, 2)
        ]
    );
    let ded: Vec<_> = collect_turn_artifact_cards(&[&c1, &pi, &cx, &fail], &cat)
        .into_iter()
        .map(|(_, m)| (m.artifact_id, m.version))
        .collect();
    assert_eq!(
        ded,
        vec![(Some("dash".into()), Some(2)), (Some("w1".into()), Some(1))]
    );
}

#[gpui::test]
fn rendered_card_click_collapsed_dedupe_and_split_pane_isolation_contracts(
    cx: &mut TestAppContext,
) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let base = std::env::temp_dir().join(format!("sage-art-click-{}", uuid::Uuid::new_v4()));
    let (profile, repo) = (base.join("profile"), base.join("repo"));
    fs::create_dir_all(&profile).unwrap();
    fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(profile).unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let (chat_a, chat_b) = (
        rt.create_chat(&proj.id).unwrap(),
        rt.create_chat(&proj.id).unwrap(),
    );
    let seed = [
        (&chat_a, "art-old", "Architecture Spec", "# Old Spec", 1000),
        (&chat_a, "art-new", "Release Notes", "# Newer Notes", 2000),
        (&chat_b, "art-b", "Secondary Plan", "# Chat B Plan", 3000),
    ];
    for (cid, id, title, body, now_ms) in seed {
        rt.upsert_chat_artifact(&CreateArtifactInput {
            id: id.into(),
            project_id: proj.id.clone(),
            chat_id: cid.clone(),
            turn_id: None,
            title: title.into(),
            kind: ArtifactKind::Markdown,
            language: None,
            summary: String::new(),
            content: body.into(),
            actionable: false,
            now_ms,
        })
        .unwrap();
    }
    let page_a = loaded_chat(
        &rt,
        &proj.id,
        &chat_a,
        vec![
            mcp_it(
                "i0",
                "mcp__sage-artifacts__sage_list_artifacts",
                "",
                r#"{"artifacts":[]}"#,
                ToolState::Completed,
            ),
            mcp_it(
                "i1",
                "mcp__sage-artifacts__sage_create_artifact",
                r#"{"id":"art-old","kind":"markdown"}"#,
                r#"{"id":"art-old","kind":"markdown","version":1}"#,
                ToolState::Completed,
            ),
            mcp_it(
                "i2",
                "sage-artifacts/sage_update_artifact",
                r#"{"id":"art-old"}"#,
                r#"{"id":"art-old","kind":"markdown","version":2}"#,
                ToolState::Completed,
            ),
            item_with(
                "i3",
                ToolState::Completed,
                ItemContent::Text {
                    role: TextRole::Assistant,
                    text: st("Done."),
                    phase: None,
                },
            ),
        ],
    );
    let page_b = loaded_chat(
        &rt,
        &proj.id,
        &chat_b,
        vec![mcp_it(
            "ib1",
            "sage_create_artifact",
            r#"{"id":"art-b","kind":"markdown"}"#,
            r#"{"id":"art-b","kind":"markdown","version":1}"#,
            ToolState::Completed,
        )],
    );
    let (ca, cb) = (chat_a.clone(), chat_b.clone());
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt);
        s.window_mode = Mode::Agent;
        s.active_project = Some(proj.clone());
        s.active_chat_id = Some(ca.clone());
        s.split_chats = Some(AgentChatSplit {
            project_id: proj.id.clone(),
            primary_chat_id: ca.clone(),
            secondary_chat_id: cb.clone(),
            split_percent: 50,
        });
        (s.sidebar_collapsed, s.overview_open, s.right_pane_open) = (true, false, false);
        s.right_pane_lens = RightPaneLens::Changes;
        s.transcript_display.tool_turn_display = ToolTurnDisplay::Collapsed;
        s.chat_pages.insert(ca, page_a);
        s.chat_pages.insert(cb, page_b);
        s
    });
    let st_win = state.clone();
    let (_v, vcx) = cx.add_window_view(move |w, cx| WorkbenchView::new(st_win, w, cx));
    let wh = vcx.update(|w, _| w.window_handle());
    vcx.simulate_window_resize(wh, gpui::size(px(1440.0), px(800.0)));
    settle(vcx);

    assert!(vcx.debug_bounds("artifact-card-item-primary-i2").is_some());
    assert!(vcx.debug_bounds("artifact-card-item-primary-i1").is_none());
    let hdr = vcx
        .debug_bounds("turn-work-hdr:closed:Worked · 1 action")
        .expect("work header");
    vcx.simulate_click(hdr.center(), Modifiers::default());
    settle(vcx);
    assert!(vcx.debug_bounds("artifact-card-item-primary-i2").is_some());
    assert!(vcx.debug_bounds("artifact-card-item-primary-i1").is_none());

    let card_a = vcx
        .debug_bounds("artifact-card-primary-art-old")
        .expect("primary card");
    vcx.simulate_click(card_a.center(), Modifiers::default());
    settle(vcx);
    assert!(vcx.debug_bounds("rp-artifact-active-art-old").is_some());
    assert!(vcx.debug_bounds("rp-artifact-active-art-new").is_none());

    let card_b = vcx
        .debug_bounds("artifact-card-secondary-art-b")
        .expect("secondary card");
    vcx.simulate_click(card_b.center(), Modifiers::default());
    settle(vcx);
    state.read_with(vcx, |s, _| {
        assert_eq!(s.active_chat_id.as_deref(), Some(chat_b.as_str()));
        assert!(s.right_pane_open && s.right_pane_lens == RightPaneLens::Artifacts);
    });
    assert!(vcx.debug_bounds("rp-artifact-active-art-b").is_some());
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn html_thumb_cache_bounds_sandbox_retention_and_boot_placeholder_contracts() {
    assert!(should_show_boot_placeholder(true, true));
    assert!(!should_show_boot_placeholder(false, true));
    assert!(!should_show_boot_placeholder(true, false));
    let over = vec![1u8; MAX_SANDBOX_RETAINED_JPEG_BYTES + 1];
    let ret_cases = [
        (false, false, b"jpeg".as_slice(), false),
        (true, true, b"jpeg".as_slice(), false),
        (true, false, &[][..], false),
        (true, false, over.as_slice(), false),
        (true, false, b"jpeg".as_slice(), true),
    ];
    for (ret, err, buf, want) in ret_cases {
        assert_eq!(retain_sandbox_frame_jpeg(ret, err, buf).is_some(), want);
    }
    let mut c = HtmlThumbCache::default();
    let k = |chat: &str, art: &str, h: u64, d: bool| HtmlThumbKey {
        chat_id: chat.into(),
        artifact_id: art.into(),
        content_hash: h,
        is_dark: d,
    };
    let ins = |c: &mut HtmlThumbCache, chat: &str, art: &str, h: u64, n: usize| {
        c.insert_bytes(
            k(chat, art, h, true),
            Arc::from(vec![h as u8; n]),
            (800, 600),
        )
        .0
    };
    assert!(!ins(&mut c, "c1", "a0", 1, 0));
    assert!(!ins(&mut c, "c1", "a0", 1, MAX_HTML_THUMB_ENTRY_BYTES + 1));
    for i in 0..MAX_HTML_THUMB_ENTRIES {
        assert!(ins(&mut c, "c1", &format!("a{i}"), i as u64, 1024));
    }
    assert!(c.get_jpeg(&k("c1", "a0", 0, true)).is_some());
    assert!(ins(&mut c, "c1", "a8", 8, 1024));
    assert_eq!(c.stats().0, MAX_HTML_THUMB_ENTRIES);
    assert!(c.contains_key(&k("c1", "a0", 0, true)) && !c.contains_key(&k("c1", "a1", 1, true)));
    assert!(
        !c.contains_key(&k("c1", "a0", 0, false)) && !c.contains_key(&k("c1", "a0", 999, true))
    );

    c.clear_raw();
    let chunk = 250 * 1024;
    for i in 0..7u64 {
        let chat = if i < 4 { "chat-a" } else { "chat-b" };
        assert!(ins(&mut c, chat, &format!("big-{i}"), i, chunk));
        assert!(c.stats().1 <= MAX_HTML_THUMB_TOTAL_BYTES);
    }
    assert_eq!(c.stats().0, 6);
    assert!(!c.contains_key(&k("chat-a", "big-0", 0, true)));
    c.purge_chat_raw("chat-a");
    assert_eq!(c.stats(), (3, 3 * chunk));
    assert!(c.contains_key(&k("chat-b", "big-4", 4, true)));
    c.clear_raw();
    assert_eq!(c.stats(), (0, 0));
}
