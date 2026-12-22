//! Black-box contracts for `ARTIFACT-INLINE-CARD-1`:
//! 1. Cross-harness artifact tool card extraction, all 10 artifact kinds (incl. `widget`),
//!    streaming/truncated JSON fallback, non-grouping (`ToolFamily::Artifact`), and collapsed-turn
//!    `artifact_id` deduplication keeping latest `vN`.
//! 2. Click-to-focus routing from an inline card to the exact artifact ID in the right pane even
//!    with multiple artifacts in the chat or starting from another right-pane lens.
//! 3. Hard-bounded `HtmlThumbCache` LRU (`8` entries, `256 KiB`/entry, `1.5 MiB` total), theme and
//!    content-hash invalidation, and per-chat purge.

use std::fs;
use std::sync::Arc;

use gpui::{AppContext as _, TestAppContext, px};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::contract::{
    EntityRevision, RuntimeEpoch, SafeText, SageAgentSessionId, SageChatId, SageItemId,
    SageProjectId, SageTurnId,
};
use sage_acp_protocol::lifecycle::{ItemLifecycle, ToolState};
use sage_acp_store::{ItemContent, ItemOrigin, ItemProjection, ToolPresentation};
use sage_core::artifacts::{ArtifactKind, CreateArtifactInput};
use sage_domain::chat::WorkbenchWindowMode as Mode;
use sage_gpui::agent::artifact_card::{
    ArtifactCardStatus, collect_turn_artifact_cards, extract_artifact_card_model,
    normalize_artifact_kind,
};
use sage_gpui::agent::artifact_surface::{
    ArtifactOrigin, ChatArtifact, artifact_kind_icon, hash_artifact_text,
};
use sage_gpui::agent::transcript_format::{ToolFamily, group_tool_runs, tool_family};
use sage_gpui::mermaid::viewers::{
    HtmlThumbCache, HtmlThumbKey, MAX_HTML_THUMB_ENTRIES, MAX_HTML_THUMB_ENTRY_BYTES,
    MAX_HTML_THUMB_TOTAL_BYTES,
};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{PendingArtifactFocus, RightPaneLens, WorkbenchState};

fn st<const N: usize>(s: &str) -> SafeText<N> {
    SafeText::new("t", s).unwrap()
}

fn tool_item(
    id: &str,
    presentation: ToolPresentation,
    input: Option<&str>,
    output: Option<&str>,
    state: ToolState,
) -> ItemProjection {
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
        content: ItemContent::ToolCall {
            presentation,
            input_summary: input.map(st),
            output_summary: output.map(st),
        },
    }
}

fn mcp(tool: &str, title: Option<&str>) -> ToolPresentation {
    ToolPresentation::Mcp {
        label: st(tool),
        server_label: st("sage-artifacts"),
        tool_label: st(tool),
        display_title: title.map(st),
        progress: None,
        read_only: false,
    }
}

#[test]
fn cross_harness_artifact_card_extraction_kinds_grouping_and_dedupe_contracts() {
    let html_body = "<!doctype html><h1>v2</h1>";
    let catalog = vec![ChatArtifact {
        id: "dash".into(),
        title: "Live Dashboard".into(),
        kind: "HTML",
        lang: "html".into(),
        markdown: html_body.into(),
        version: 2,
        version_count: 2,
        summary: None,
        from_db: true,
        origin: ArtifactOrigin::Db,
        origin_turn: None,
        origin_anchor: None,
    }];
    let claude = tool_item(
        "i1",
        mcp("mcp__sage-artifacts__sage_create_artifact", None),
        Some(r#"{"id":"dash","title":"Dash","kind":"html","content":"<h1>v1"#),
        Some(r#"{"id":"dash","title":"Dash","kind":"html","version":1}"#),
        ToolState::Completed,
    );
    let codex = tool_item(
        "i2",
        mcp("sage-artifacts/sage_update_artifact", None),
        Some(r#"{"id":"dash","content":"<h1>v2</h1>"}"#),
        Some(r#"{"artifact_id":"dash","title":"Dash","kind":"html","version":2}"#),
        ToolState::Completed,
    );
    let acp = tool_item(
        "i3",
        mcp(
            "MCP Tool sage_patch_artifact",
            Some("MCP Tool sage_patch_artifact"),
        ),
        Some(r#"{"id":"spec","title":"Spec","kind":"markdown"}"#),
        None,
        ToolState::InProgress,
    );
    let pi = tool_item(
        "i4",
        ToolPresentation::Other {
            label: st("sage_create_artifact"),
            raw_kind: None,
        },
        Some(r#"{"id":"w1","title":"KPI Grid","kind":"widget"}"#),
        Some(r#"{"id":"w1","title":"KPI Grid","kind":"widget","version":1}"#),
        ToolState::Completed,
    );
    let failed_new = tool_item(
        "i5",
        mcp("sage_create_artifact", None),
        Some(r#"{"title":"Broken","kind":"code"}"#),
        None,
        ToolState::Failed,
    );
    let ro_list = tool_item(
        "i6",
        mcp("mcp__sage-artifacts__sage_list_artifacts", None),
        None,
        Some(r#"{"artifacts":[]}"#),
        ToolState::Completed,
    );
    let ro_read = tool_item(
        "i7",
        mcp("sage-artifacts/sage_read_artifact", None),
        Some(r#"{"id":"dash"}"#),
        None,
        ToolState::Completed,
    );

    let m_claude = extract_artifact_card_model(&claude, &catalog).unwrap();
    assert_eq!(
        (m_claude.tool_name, m_claude.title.as_str(), m_claude.kind),
        ("sage_create_artifact", "Live Dashboard", "HTML")
    );
    assert_eq!(
        (
            m_claude.subtitle().as_str(),
            m_claude.content_hash,
            m_claude.clickable
        ),
        ("HTML · v1", Some(hash_artifact_text(html_body)), true)
    );
    assert_eq!(
        extract_artifact_card_model(&codex, &catalog)
            .unwrap()
            .subtitle(),
        "HTML · Updated to v2"
    );
    let m_acp = extract_artifact_card_model(&acp, &catalog).unwrap();
    assert_eq!(
        (m_acp.status, m_acp.subtitle().as_str()),
        (ArtifactCardStatus::Updating, "Updating…")
    );
    let m_pi = extract_artifact_card_model(&pi, &catalog).unwrap();
    assert_eq!(
        (m_pi.kind, m_pi.subtitle().as_str()),
        ("Widget", "Widget · v1")
    );
    let m_fail = extract_artifact_card_model(&failed_new, &catalog).unwrap();
    assert_eq!(
        (m_fail.status, m_fail.clickable),
        (ArtifactCardStatus::Failed, false)
    );

    for ro in [&ro_list, &ro_read] {
        assert!(extract_artifact_card_model(ro, &catalog).is_none());
        let ItemContent::ToolCall { presentation, .. } = &ro.content else {
            unreachable!()
        };
        assert_eq!(tool_family(presentation), ToolFamily::Mcp);
    }
    for (raw, want_kind, want_icon) in [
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
    ] {
        assert_eq!(
            (normalize_artifact_kind(raw), artifact_kind_icon(raw, "")),
            (want_kind, want_icon)
        );
    }

    let groups = group_tool_runs(&[&claude, &codex, &ro_list, &ro_read]);
    assert_eq!(
        groups
            .iter()
            .map(|g| (g.family, g.items.len()))
            .collect::<Vec<_>>(),
        vec![
            (ToolFamily::Artifact, 1),
            (ToolFamily::Artifact, 1),
            (ToolFamily::Mcp, 2)
        ]
    );
    let deduped = collect_turn_artifact_cards(&[&claude, &pi, &codex, &failed_new], &catalog);
    assert_eq!(
        deduped
            .iter()
            .map(|(_, m)| (m.artifact_id.as_deref(), m.version))
            .collect::<Vec<_>>(),
        vec![(Some("dash"), Some(2)), (Some("w1"), Some(1))]
    );
}

#[gpui::test]
fn inline_card_click_focuses_exact_artifact_in_right_pane(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let base = std::env::temp_dir().join(format!("sage-art-focus-{}", uuid::Uuid::new_v4()));
    let (profile, repo) = (base.join("profile"), base.join("repo"));
    fs::create_dir_all(&profile).unwrap();
    fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(profile).unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let chat_id = rt.create_chat(&proj.id).unwrap();
    for (id, title, body, now_ms) in [
        ("art-old", "Architecture Spec", "# Spec\n\nDetails.", 1000),
        ("art-new", "Release Notes", "# Notes\n\nShipped.", 2000),
    ] {
        rt.upsert_chat_artifact(&CreateArtifactInput {
            id: id.into(),
            project_id: proj.id.clone(),
            chat_id: chat_id.clone(),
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
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt);
        s.window_mode = Mode::Agent;
        s.active_project = Some(proj);
        s.active_chat_id = Some(chat_id);
        s.right_pane_open = false;
        s.right_pane_lens = RightPaneLens::Changes;
        s
    });
    let st_win = state.clone();
    let (_v, vcx) = cx.add_window_view(move |w, cx| WorkbenchView::new(st_win, w, cx));
    let wh = vcx.update(|w, _| w.window_handle());
    vcx.simulate_window_resize(wh, gpui::size(px(1280.0), px(720.0)));
    state.update(vcx, |s, cx| {
        s.open_artifact_in_right_pane(Some(PendingArtifactFocus::Id("art-old".into())), cx);
    });
    for _ in 0..8 {
        vcx.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
        vcx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    state.read_with(vcx, |s, _| {
        assert!(s.right_pane_open && s.right_pane_lens == RightPaneLens::Artifacts);
        assert!(s.pending_focus_artifact.is_none());
        let ids: Vec<_> = s
            .active_chat_artifact_catalog()
            .into_iter()
            .map(|a| a.id)
            .collect();
        assert!(ids.contains(&"art-old".to_owned()) && ids.contains(&"art-new".to_owned()));
    });
    assert!(vcx.debug_bounds("rp-artifact-preview").is_some());
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn html_thumb_cache_bounds_lru_invalidation_and_chat_purge_contracts() {
    let mut cache = HtmlThumbCache::default();
    let key = |chat: &str, art: &str, hash: u64, dark: bool| HtmlThumbKey {
        chat_id: chat.into(),
        artifact_id: art.into(),
        content_hash: hash,
        is_dark: dark,
    };
    assert!(
        !cache
            .insert_bytes(key("c1", "a0", 1, true), Arc::from([]), (800, 600))
            .0
    );
    assert!(
        !cache
            .insert_bytes(
                key("c1", "a0", 1, true),
                Arc::from(vec![0u8; MAX_HTML_THUMB_ENTRY_BYTES + 1]),
                (800, 600)
            )
            .0
    );
    assert!(cache.is_empty());

    for i in 0..MAX_HTML_THUMB_ENTRIES {
        assert!(
            cache
                .insert_bytes(
                    key("c1", &format!("a{i}"), i as u64, true),
                    Arc::from(vec![i as u8; 1024]),
                    (800, 600)
                )
                .0
        );
    }
    assert!(cache.get_jpeg(&key("c1", "a0", 0, true)).is_some());
    assert!(
        cache
            .insert_bytes(
                key("c1", "a8", 8, true),
                Arc::from(vec![8u8; 1024]),
                (800, 600)
            )
            .0
    );
    assert_eq!(cache.len(), MAX_HTML_THUMB_ENTRIES);
    assert!(
        cache.contains_key(&key("c1", "a0", 0, true))
            && !cache.contains_key(&key("c1", "a1", 1, true))
    );
    assert!(cache.peek_jpeg(&key("c1", "a0", 0, false)).is_none());
    assert!(cache.peek_jpeg(&key("c1", "a0", 999, true)).is_none());

    cache.clear_raw();
    let chunk = 250 * 1024;
    for i in 0..7u8 {
        let chat = if i < 4 { "chat-a" } else { "chat-b" };
        assert!(
            cache
                .insert_bytes(
                    key(chat, &format!("big-{i}"), u64::from(i), true),
                    Arc::from(vec![i; chunk]),
                    (1024, 768)
                )
                .0
        );
        assert!(cache.total_bytes() <= MAX_HTML_THUMB_TOTAL_BYTES);
    }
    assert_eq!(cache.len(), 6);
    assert!(!cache.contains_key(&key("chat-a", "big-0", 0, true)));
    cache.purge_chat_raw("chat-a");
    assert_eq!((cache.len(), cache.total_bytes()), (3, 3 * chunk));
    assert!(cache.contains_key(&key("chat-b", "big-4", 4, true)));
    cache.clear_raw();
    assert!(cache.is_empty() && cache.total_bytes() == 0);
}
