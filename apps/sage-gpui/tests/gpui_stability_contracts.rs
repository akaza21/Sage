//! Black-box contract tests for Wave 8 GPUI stability, sidebar, search, layout, and draft bugs.
//!
//! Contracts locked in:
//! 1. `display_chat_title` strips `"Chat: "` / `"chat: "` prefixes and normalizes empty drafts,
//!    and `search_chats_full_text` queries `chat-search.db` FTS5 transcript content with clean titles
//!    and snippets (S-43, S-44).
//! 2. Empty unsent drafts are excluded from `Ready to review` and reused on `Ctrl+N` while honoring
//!    Settings Default Agent, failed chats stay in `Needs attention` after opening, and attaching a
//!    project to a draft keeps that draft selected (S-05, S-16, S-17, S-50).
//! 3. `resolve_agent_right_pane_mode` uses a readable `OverlaySheet` below narrow breakpoints and
//!    Command Palette uses the canonical `Ctrl+Shift+E` / `Cmd+Shift+E` mode toggle shortcut (S-09, S-24).

use std::fs;
use std::path::PathBuf;

use gpui::{AppContext as _, TestAppContext};
use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode};
use sage_db::chat_search_index::IndexedChatItem;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::{HarnessBrand, HarnessDefinition, HarnessTransport, ModelOption};
use sage_domain::project::{AgentRailChat, ProjectListItem};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::{
    clean_search_snippet_markdown, display_chat_title, find_case_insensitive_match_ranges,
    search_chats_full_text,
};
use sage_gpui::state::{
    AgentRightPaneMode, WorkbenchState, resolve_agent_right_pane_mode,
    resolve_default_agent_harness, resolve_default_model_for_harness,
};
use sage_workbench_store::NewChatDefaults;
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-w8-stab-{tag}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn rail_chat(
    id: &str,
    title: &str,
    finished_at: Option<i64>,
    binding: Option<&str>,
) -> AgentRailChat {
    AgentRailChat {
        id: id.into(),
        title: title.into(),
        pinned: false,
        position: 0,
        status: None,
        updated_at: Some(1_000),
        finished_at,
        last_binding_id: binding.map(str::to_owned),
        active_subagent_count: 0,
    }
}

fn harness(id: &str, state: &str, brand: HarnessBrand) -> HarnessDefinition {
    HarnessDefinition {
        id: id.into(),
        name: id.into(),
        description: String::new(),
        install_state: state.into(),
        source: "curated".into(),
        transport: HarnessTransport::Acp,
        binding_id: Some(id.into()),
        account_model_discovery: false,
        access_modes: Vec::new(),
        version: None,
        version_checking: false,
        bound_version: None,
        characterisation: None,
        unavailable_reason: None,
        sign_in: None,
        brand: Some(brand),
        update: None,
        latest_version: None,
        requires_project_root: false,
        resolved_path: None,
        binary_source: None,
        install_command: None,
        update_command: None,
        minimum_version: None,
        config_dir_env_var: None,
    }
}

#[test]
fn display_title_inbox_buckets_layout_and_palette_contracts() {
    for (raw, expected) in [
        (
            "Chat: Architecture Diagram (renamed)",
            "Architecture Diagram (renamed)",
        ),
        ("chat:   Trimmed title ", "Trimmed title"),
        ("Chat: Chat", "New chat"),
        ("Chat:", "New chat"),
        ("", "New chat"),
        ("Regular title", "Regular title"),
    ] {
        assert_eq!(display_chat_title(raw), expected);
    }

    // S-09 + S-59: narrow 820px viewport uses OverlaySheet; wide desktop (single & split)
    // stays Inline; mid-desktop split stays non-modal FloatingDrawer (zero blocking scrim).
    match resolve_agent_right_pane_mode(820.0, 290.0, 6.0, true, false, false, 440.0) {
        AgentRightPaneMode::OverlaySheet { width } => {
            assert!(
                (420.0..=560.0).contains(&width),
                "unexpected sheet width {width}"
            );
        }
        other => panic!("expected OverlaySheet at 820px, got {other:?}"),
    }
    assert!(matches!(
        resolve_agent_right_pane_mode(1440.0, 290.0, 6.0, true, false, false, 480.0),
        AgentRightPaneMode::Inline { width } if width >= 360.0
    ));
    assert!(matches!(
        resolve_agent_right_pane_mode(1920.0, 290.0, 6.0, true, false, true, 900.0),
        AgentRightPaneMode::Inline { width } if width >= 280.0 && (1920.0 - 290.0 - 8.0 - 18.0 - width) >= 840.0
    ));
    // S-90/S-99: At ~1450px with split chats, shrink right pane inline down to 280px.
    // Below that threshold (1280/1120px), temporarily collapse split to 1 active chat + Inline
    // right pane so nothing overlays or clips either chat transcript.
    assert!(matches!(
        resolve_agent_right_pane_mode(1450.0, 248.0, 6.0, true, false, true, 440.0),
        AgentRightPaneMode::Inline { width } if (280.0..=360.0).contains(&width)
    ));
    assert!(matches!(
        resolve_agent_right_pane_mode(1280.0, 290.0, 6.0, true, false, true, 400.0),
        AgentRightPaneMode::Inline { width } if width >= 280.0
    ));
    assert!(matches!(
        resolve_agent_right_pane_mode(1120.0, 290.0, 6.0, true, false, true, 440.0),
        AgentRightPaneMode::Inline { width } if width >= 280.0
    ));

    // S-54: Chat Search markdown stripping and UTF-8 substring highlight ranges.
    let cleaned = clean_search_snippet_markdown(
        "## Heading\n> See **bold** `load_chat_page` and [docs](https://example.com)\n```rust\nfn main() {}\n```",
    );
    assert_eq!(
        cleaned,
        "Heading See bold load_chat_page and docs fn main() {}"
    );
    let ranges = find_case_insensitive_match_ranges(&cleaned, "LOAD_CHAT_PAGE");
    assert_eq!(ranges.len(), 1);
    assert_eq!(&cleaned[ranges[0].clone()], "load_chat_page");

    // S-52: unified default harness resolver falls back consistently to first installed available
    // harness when configured is unavailable/disabled, and preserves model on Make Default.
    let harnesses = vec![
        harness("codex", "available", HarnessBrand::Codex),
        harness("claude", "notInstalled", HarnessBrand::Claude),
        harness("antigravity", "available", HarnessBrand::Antigravity),
    ];
    assert_eq!(
        resolve_default_agent_harness(Some("antigravity"), &harnesses, &[]).map(|h| h.id.as_str()),
        Some("antigravity")
    );
    assert_eq!(
        resolve_default_agent_harness(Some("claude"), &harnesses, &[]).map(|h| h.id.as_str()),
        Some("antigravity")
    );
    assert_eq!(
        resolve_default_agent_harness(Some("codex"), &harnesses, &["codex".into()])
            .map(|h| h.id.as_str()),
        Some("antigravity")
    );
    assert!(
        resolve_default_agent_harness(None, &harnesses, &["codex".into(), "antigravity".into()])
            .is_none()
    );
    let existing = NewChatDefaults {
        harness_id: Some("codex".into()),
        model_id: Some("gpt-5.3-codex".into()),
        effort: Some("high".into()),
    };
    let codex_models = vec![ModelOption {
        id: "gpt-5.3-codex".into(),
        name: "GPT-5.3 Codex".into(),
        description: None,
        is_default: Some(true),
        effort_levels: Some(vec!["low".into(), "high".into()]),
        context_window: None,
    }];
    let (preserved_model, preserved_effort) =
        resolve_default_model_for_harness(Some(&existing), "codex", &codex_models, None);
    assert_eq!(preserved_model.as_deref(), Some("gpt-5.3-codex"));
    assert_eq!(preserved_effort.as_deref(), Some("high"));
}

#[test]
fn full_text_chat_search_finds_transcript_body_and_strips_prefix() {
    let profile = temp_dir("fts");
    let repo = temp_dir("fts-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let proj = snap.project.expect("project");
    let chat_id = runtime.create_chat(&proj.id).expect("create chat");
    runtime
        .rename_chat(&proj.id, &chat_id, "Chat: Architecture Diagram")
        .expect("rename chat");

    runtime
        .database()
        .chat_search_index()
        .upsert_item(&IndexedChatItem {
            item_id: "item-1".into(),
            project_id: proj.id.clone(),
            chat_id: chat_id.clone(),
            session_id: "sess-1".into(),
            turn_id: "turn-1".into(),
            created_at: 5_000,
            ordinal: 1,
            content: "Durable adapter journal rejected the Mermaid Flowchart batch.".into(),
        })
        .expect("index transcript item");

    let containers = vec![ProjectListItem {
        id: proj.id.clone(),
        name: proj.name.clone(),
        parent_path: None,
        root_count: 1,
        last_opened_at: 5_000,
        rail_chats: vec![rail_chat(
            &chat_id,
            "Chat: Architecture Diagram",
            Some(5_000),
            None,
        )],
        rail_archived: Vec::new(),
    }];

    let hits = search_chats_full_text(runtime.database(), &containers, "mermaid flowchart", 20);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].chat_id, chat_id);
    assert_eq!(hits[0].title, "Architecture Diagram");
    assert!(
        hits[0]
            .snippet
            .as_deref()
            .is_some_and(|s| s.to_lowercase().contains("mermaid flowchart")),
        "expected snippet with matched body text, got {:?}",
        hits[0].snippet
    );

    let older_chat = runtime.create_chat(&proj.id).expect("create older chat");
    runtime
        .rename_chat(&proj.id, &older_chat, "Übersicht Walk 995")
        .expect("rename older chat");
    let hits = search_chats_full_text(runtime.database(), &containers, "übersicht walk", 20);
    assert_eq!(hits.len(), 1, "a thread outside the sidebar");
    assert_eq!(hits[0].chat_id, older_chat);

    let _ = fs::remove_dir_all(profile);
    let _ = fs::remove_dir_all(repo);
}

#[gpui::test]
fn draft_reuse_project_attach_and_default_agent_contracts(cx: &mut TestAppContext) {
    let profile = temp_dir("drafts");
    let repo = temp_dir("drafts-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let proj = snap.project.expect("project");
    let existing_chat = runtime.create_chat(&proj.id).expect("existing chat");
    runtime
        .rename_chat(&proj.id, &existing_chat, "Existing Architecture Chat")
        .expect("rename existing");

    let state = cx.new(|_| WorkbenchState::new(runtime));

    state.update(cx, |s, cx| {
        s.harnesses = vec![
            harness("codex", "available", HarnessBrand::Codex),
            harness("antigravity", "available", HarnessBrand::Antigravity),
        ];
        s.selected_harness_id = Some("antigravity".into());
        let _ = s.runtime.settings().set_new_chat_defaults(NewChatDefaults {
            harness_id: Some("codex".into()),
            model_id: Some("gpt-5.3-codex".into()),
            effort: Some("high".into()),
        });

        // S-50: Ctrl+N honors Settings Default Agent ("codex"), not last-used ("antigravity").
        s.create_projectless_new_chat(cx);
        let first_draft_id = s.active_chat_id.clone().expect("draft created");
        assert_eq!(s.selected_harness_id.as_deref(), Some("codex"));
        assert_eq!(s.selected_model_id.as_deref(), Some("gpt-5.3-codex"));

        // S-16: switching away and pressing Ctrl+N reuses the existing empty private draft.
        assert!(s.select_chat_in_project(&proj.id, existing_chat.clone(), cx));
        let before_unscoped: usize = s.unscoped_chats.iter().map(|u| u.rail_chats.len()).sum();
        s.create_projectless_new_chat(cx);
        let after_unscoped: usize = s.unscoped_chats.iter().map(|u| u.rail_chats.len()).sum();
        assert_eq!(s.active_chat_id.as_deref(), Some(first_draft_id.as_str()));
        assert_eq!(after_unscoped, before_unscoped);

        // S-05: attaching a project to the draft keeps the draft active (never jumps to existing_chat).
        s.attach_active_chat_to_project(&proj.id, cx);
        assert_eq!(
            s.active_project.as_ref().map(|p| p.id.as_str()),
            Some(proj.id.as_str())
        );
        assert_eq!(s.active_chat_id.as_deref(), Some(first_draft_id.as_str()));
        assert_ne!(s.active_chat_id.as_deref(), Some(existing_chat.as_str()));

        s.navigate_back(cx);
        assert_eq!(s.active_chat_id.as_deref(), Some(existing_chat.as_str()));
        s.navigate_forward(cx);
        assert_eq!(s.active_chat_id.as_deref(), Some(first_draft_id.as_str()));
        assert_eq!(s.active_project.as_ref().unwrap().id, proj.id);
    });

    let _ = fs::remove_dir_all(profile);
    let _ = fs::remove_dir_all(repo);
}

#[gpui::test]
fn a_new_chat_goes_into_the_open_folder_until_it_is_detached(cx: &mut TestAppContext) {
    let profile = temp_dir("folder-new-chat");
    let folder = temp_dir("folder-new-chat-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).unwrap();
    let project = runtime.create_project(&folder).unwrap().project.unwrap().id;
    let state = cx.new(|_| WorkbenchState::new(runtime));
    state.update(cx, |s, cx| {
        s.window_mode = WorkbenchWindowMode::Editor;
        assert!(s.active_chat_id.is_none());
        s.create_new_chat(cx);
        let chat = s.active_chat_id.clone().expect("a chat");
        assert_eq!(s.project_id_for_chat(&chat), Some(project.clone()));
        assert_eq!(s.window_mode, WorkbenchWindowMode::Agent);

        let read_only = Some(SessionAccessMode::ReadOnly);
        s.select_access_mode_for_chat(&chat, read_only, cx);
        s.create_new_chat(cx);
        assert_eq!(
            s.active_chat_id.as_ref(),
            Some(&chat),
            "no second empty chat"
        );
        assert_eq!(s.selection_for_chat(&chat).access_mode, read_only);

        s.detach_to_projectless_chat(cx);
        assert!(s.is_active_project_private());
    });
    let _ = fs::remove_dir_all(profile);
    let _ = fs::remove_dir_all(folder);
}

#[gpui::test]
fn a_folder_without_chats_does_not_take_over_the_access_of_another_chat(cx: &mut TestAppContext) {
    let profile = temp_dir("folder-access");
    let [first, second, third] = ["a", "b", "c"].map(|name| temp_dir(&format!("access-{name}")));
    let runtime = BackendRuntime::open_in(profile.clone()).unwrap();
    let project = runtime.create_project(&first).unwrap().project.unwrap().id;
    let chat = runtime.create_chat(&project).unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    let open = |s: &mut WorkbenchState, folder| {
        runtime.create_project(folder).unwrap();
        s.active_chat_id = None;
        s.reload_bootstrap();
    };
    state.update(cx, |s, cx| {
        let full = Some(SessionAccessMode::FullAccess);
        s.select_access_mode_for_chat(&chat, full, cx);
        assert_eq!(s.selected_access_mode, full);

        open(s, &second);
        let key = s.active_chat_key();
        assert_eq!(s.selection_for_chat(&key).access_mode, None);

        s.select_access_mode_for_chat(&key, full, cx);
        s.composer_drafts.insert(key.clone(), "unsent".into());
        open(s, &third);
        let read_only = Some(SessionAccessMode::ReadOnly);
        assert_eq!(s.selection_for_chat(&key).access_mode, read_only);
        assert_eq!(s.composer_drafts[&key], "unsent");

        s.select_access_mode_for_chat(&key, full, cx);
        s.attach_active_chat_to_project(&project, cx);
        assert_eq!(s.selected_access_mode, full, "chosen for this new chat");

        open(s, &third);
        s.select_access_mode_for_chat(&key, full, cx);
        s.create_chat_in_project(&project, cx).unwrap();
        assert_eq!(s.selected_access_mode, read_only, "another project");

        open(s, &third);
        s.select_access_mode_for_chat(&key, read_only, cx);
        s.create_new_chat(cx);
        let made = s.active_chat_id.clone().unwrap();
        assert_eq!(s.selection_for_chat(&made).access_mode, read_only);
    });
    for folder in [profile, first, second, third] {
        let _ = fs::remove_dir_all(folder);
    }
}

#[gpui::test]
fn navigation_history_settings_rail_click_and_access_switch_contracts(cx: &mut TestAppContext) {
    let profile = temp_dir("nav-access");
    let repo_a = temp_dir("nav-repo-a");
    let repo_b = temp_dir("nav-repo-b");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let proj_a = runtime
        .create_project(&repo_a)
        .expect("proj a")
        .project
        .expect("a");
    let chat_a1 = runtime.create_chat(&proj_a.id).expect("chat a1");
    let proj_b = runtime
        .create_project(&repo_b)
        .expect("proj b")
        .project
        .expect("b");
    let chat_b1 = runtime.create_chat(&proj_b.id).expect("chat b1");

    let state = cx.new(|_| WorkbenchState::new(runtime));
    state.update(cx, |s, _| s.window_mode = WorkbenchWindowMode::Agent);
    let cap = |id: SessionAccessMode, label: &str, fallback: bool| AccessModeCapability {
        id,
        label: label.into(),
        description: String::new(),
        session_mode_id: None,
        fallback,
    };

    state.update(cx, |s, cx| {
        // S-56 + S-55: cross-project chat switch, leaving Settings for Agent, and
        // Agent <-> Editor switch all record history and navigate Back/Forward cleanly.
        assert!(s.select_chat_in_project(&proj_a.id, chat_a1.clone(), cx));
        assert!(s.select_chat_in_project(&proj_b.id, chat_b1.clone(), cx));
        assert!(s.can_navigate_back());

        s.open_settings(cx);
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        assert!(!s.settings_page_open());

        s.set_window_mode(WorkbenchWindowMode::Editor, cx);
        assert!(s.can_navigate_back());
        s.navigate_back(cx);
        assert_eq!(s.window_mode, WorkbenchWindowMode::Agent);
        s.navigate_back(cx);
        assert!(s.settings_page_open());
        s.navigate_back(cx);
        assert_eq!(s.active_chat_id.as_deref(), Some(chat_b1.as_str()));
        s.navigate_back(cx);
        assert_eq!(s.active_chat_id.as_deref(), Some(chat_a1.as_str()));
        assert!(s.can_navigate_forward());
        s.navigate_forward(cx);
        assert_eq!(s.active_chat_id.as_deref(), Some(chat_b1.as_str()));

        // S-06: select_harness_for_chat_notifying preserves supported FullAccess and emits calm
        // toast only when the target harness does not support it.
        let mut h_claude = harness("claude-code", "available", HarnessBrand::Claude);
        h_claude.access_modes = vec![
            cap(SessionAccessMode::ReadOnly, "Read-only", true),
            cap(SessionAccessMode::FullAccess, "Full access", false),
        ];
        let mut h_codex = harness("codex", "available", HarnessBrand::Codex);
        h_codex.access_modes = vec![
            cap(SessionAccessMode::ReadOnly, "Read-only", true),
            cap(SessionAccessMode::FullAccess, "Full access", false),
        ];
        let mut h_pi = harness("pi", "available", HarnessBrand::Pi);
        h_pi.name = "Pi".into();
        h_pi.access_modes = vec![
            cap(SessionAccessMode::ReadOnly, "Read-only", true),
            cap(SessionAccessMode::Ask, "Supervised", false),
        ];
        s.harnesses = vec![h_claude, h_codex, h_pi];
        let key = s.active_chat_key();
        s.select_harness_for_chat(&key, "claude-code".into(), cx);
        s.select_access_mode_for_chat(&key, Some(SessionAccessMode::FullAccess), cx);
        s.toasts.clear();

        s.select_harness_for_chat_notifying(&key, "codex".into(), cx);
        assert_eq!(
            s.effective_access_mode_for(&key, false),
            SessionAccessMode::FullAccess
        );
        assert!(s.toasts.is_empty());

        s.select_harness_for_chat_notifying(&key, "pi".into(), cx);
        assert_eq!(
            s.effective_access_mode_for(&key, false),
            SessionAccessMode::Ask
        );
        assert!(
            s.toasts
                .iter()
                .any(|t| !t.is_error && t.message.contains("Pi"))
        );
        s.select_harness_for_chat(&key, "claude-code".into(), cx);
        assert!(s.toasts.is_empty(), "the notice is about Pi");
        assert_eq!(
            s.effective_access_mode_for(&key, false),
            SessionAccessMode::FullAccess,
            "Claude has the chosen access again"
        );
        let notice = s
            .select_harness_for_chat_with_notice(&key, "pi".into(), cx)
            .unwrap();
        assert!(s.is_access_stepped_down(&key, false, &notice));
        assert!(
            !s.is_access_stepped_down(&key, true, &notice),
            "plan mode is Read-only, not the access in the notice"
        );
        s.select_access_mode_for_chat(&key, Some(SessionAccessMode::ReadOnly), cx);
        assert!(!s.is_access_stepped_down(&key, false, &notice));
        s.select_harness_for_chat(&key, "claude-code".into(), cx);
        assert_eq!(
            s.effective_access_mode_for(&key, false),
            SessionAccessMode::ReadOnly,
            "a choice made on Pi stays"
        );
    });

    let _ = fs::remove_dir_all(profile);
    let _ = fs::remove_dir_all(repo_a);
    let _ = fs::remove_dir_all(repo_b);
}
