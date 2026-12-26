//! Wave 31/33 F1, F2 & U1–U7 contract tests:
//! 1. F2 + U1/U2/U3/U4: Full subagent transcript paging (>20 turns & >256 items/turn),
//!    nested Collaboration rows non-clickable, Escape / Alt+Left keystrokes popping one level,
//!    and physically clicking the chat crumb restoring real rendered scroll position.
//! 2. F1 + U4/U7: File link opens Editor File tab with aligned BackButton, Editor File tab and
//!    Agent Files-tree right-click menus expose Open Externally + Reveal in Folder, and clicking
//!    BackButton or pressing Alt+Left restores Agent mode, split slot, and real scroll offset.
//! 3. U5/U6/U7: Narrow 360px breadcrumb clips before header buttons & collapses project to icon,
//!    `is_safe_external_open_path` rejects executables/scripts/UNC, and Rule 8 deletions hold.

use std::path::{Path, PathBuf};

use gpui::{
    AppContext as _, IntoElement, Modifiers, MouseButton, MouseDownEvent, ParentElement as _,
    ScrollDelta, ScrollEvent, Styled as _, TestAppContext, VisualTestContext, div, point, px, size,
};
use sage_acp_protocol::codex_protocol::{
    ChildItem, ChildTextRole, ChildTranscriptSnapshot, ChildTurn,
};
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, RuntimeEpoch, SafeText, SageAgentSessionId, SageItemId, SageTurnId,
};
use sage_acp_protocol::intent::{NormalizedPayload, ToolCategory, ToolExecution};
use sage_acp_protocol::lifecycle::{ItemLifecycle, ToolState, TurnState};
use sage_acp_store::{ItemContent, ItemOrigin, ItemProjection, TextRole, TurnProjection};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::HarnessBrand;
use sage_gpui::agent::{
    MAX_INLINE_SUBAGENT_CRUMBS, SUBAGENT_PAGE_TURNS, compute_breadcrumb_crumbs,
    md_links::handle_markdown_link_click, project_child_transcript_chunks,
};
use sage_gpui::file_actions::is_safe_external_open_path;
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{
    ActiveOverlay, EditorTab, EditorTabKind, LoadedChat, RightPaneLens, SubagentTranscriptRequest,
    WorkbenchState,
};
use sage_ui_model::{ChatViewModelCache, EditorChatPopoverMode};
use uuid::Uuid;

struct Wave31Host {
    view: gpui::Entity<WorkbenchView>,
    width: f32,
}

impl gpui::Render for Wave31Host {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .w(px(self.width))
            .h(px(720.0))
            .child(self.view.clone())
    }
}

fn draw_settle(vcx: &mut VisualTestContext) {
    for _ in 0..4 {
        vcx.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
        vcx.run_until_parked();
    }
}

fn static_sel(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected debug_bounds for `{selector}`"));
    vcx.simulate_click(b.center(), Modifiers::default());
    draw_settle(vcx);
}

fn right_click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected debug_bounds for `{selector}`"));
    vcx.simulate_event(MouseDownEvent {
        button: MouseButton::Right,
        position: b.center(),
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    draw_settle(vcx);
}

fn wheel_selector_up(
    vcx: &mut VisualTestContext,
    selector: &'static str,
    steps: usize,
    delta_y: f32,
) {
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected debug_bounds for `{selector}`"));
    for _ in 0..steps {
        vcx.simulate_event(ScrollEvent {
            position: b.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(delta_y))),
            modifiers: Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: Default::default(),
        });
        draw_settle(vcx);
    }
}

fn seed_long_chat_page(
    rt: &BackendRuntime,
    proj_id: &str,
    chat_id: &str,
    title: &str,
) -> (LoadedChat, String) {
    let mut page = rt.load_chat_page(proj_id, chat_id).expect("load chat page");
    page.title = SafeText::new("title", title).expect("title");
    let sid = SageAgentSessionId::parse(Uuid::new_v4().to_string()).unwrap();
    let para = "Long transcript paragraph for scroll preservation testing across F1 and F2 navigation transitions. ".repeat(14);
    let mut turns = Vec::new();
    let mut mid_turn_id = String::new();
    for ord in 1..=12u64 {
        let tid = SageTurnId::parse(Uuid::new_v4().to_string()).unwrap();
        if ord == 8 {
            mid_turn_id = tid.as_str().to_owned();
        }
        let iid = SageItemId::parse(Uuid::new_v4().to_string()).unwrap();
        turns.push(TurnProjection {
            conversation_target: true,
            attached_context: Vec::new(),
            session_action: None,
            command: None,
            id: tid.clone(),
            session_id: sid.clone(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            ordinal: ord,
            state: TurnState::Completed,
            revision: EntityRevision::new(1).unwrap(),
            created_at: (ord as i64) * 1000,
            updated_at: (ord as i64) * 1000 + 500,
            terminal_at: Some((ord as i64) * 1000 + 500),
            usage: None,
            terminal_reason: None,
            items: BoundedVec::new(
                "items",
                vec![ItemProjection {
                    id: iid,
                    project_id: page.project_id.clone(),
                    chat_id: page.chat_id.clone(),
                    session_id: sid.clone(),
                    turn_id: tid,
                    runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                    ordinal: 1,
                    origin: ItemOrigin::Primary,
                    activity_id: None,
                    lifecycle: ItemLifecycle::Completed,
                    revision: EntityRevision::new(1).unwrap(),
                    created_at: (ord as i64) * 1000,
                    updated_at: (ord as i64) * 1000 + 500,
                    terminal_at: Some((ord as i64) * 1000 + 500),
                    tool_state: None,
                    content: ItemContent::Text {
                        role: TextRole::Assistant,
                        text: SafeText::new("text", format!("## Section {ord}\n\n{para}")).unwrap(),
                        phase: None,
                    },
                }],
            )
            .unwrap(),
            activities: BoundedVec::default(),
            browser_operations: BoundedVec::default(),
            browser_operations_collapsed: 0,
            session_activities: Vec::new(),
        });
    }
    turns.reverse();
    page.turns = BoundedVec::new("turns", turns).unwrap();
    let mut cache = ChatViewModelCache::new();
    let view = cache.apply_page(&page).clone();
    (LoadedChat { page, cache, view }, mid_turn_id)
}

fn build_large_child_snapshot() -> ChildTranscriptSnapshot {
    let mut turns = Vec::with_capacity(25);
    for t in 1..=24usize {
        turns.push(ChildTurn {
            id: format!("ct-{t}"),
            status: "completed".into(),
            items: vec![ChildItem {
                id: format!("ci-{t}-1"),
                role: Some(ChildTextRole::Assistant),
                observed_sequence: Some(1),
                lifecycle: ItemLifecycle::Completed,
                tool_state: None,
                payload: NormalizedPayload::Text {
                    text: SafeText::new("text", format!("Child turn {t} summary")).unwrap(),
                    phase: None,
                },
            }],
        });
    }
    let mut items_25 = Vec::with_capacity(301);
    items_25.push(ChildItem {
        id: "ci-25-nested-col".into(),
        role: None,
        observed_sequence: Some(1),
        lifecycle: ItemLifecycle::Completed,
        tool_state: Some(ToolState::Completed),
        payload: NormalizedPayload::Collaboration {
            label: SafeText::new("label", "Nested Explorer").unwrap(),
            message: Some(SafeText::new("message", "Nested child work").unwrap()),
            receiver_labels: BoundedVec::default(),
            operation: Some(SafeText::new("op", "spawn").unwrap()),
            agent_key: Some(SafeText::new("key", "grandchild-thread").unwrap()),
            agent_keys: BoundedVec::default(),
            agent_states: BoundedVec::default(),
            model: None,
            reasoning_effort: None,
        },
    });
    for i in 2..=300usize {
        items_25.push(ChildItem {
            id: format!("ci-25-{i}"),
            role: None,
            observed_sequence: Some(i as u64),
            lifecycle: ItemLifecycle::Completed,
            tool_state: Some(ToolState::Completed),
            payload: NormalizedPayload::ToolCall {
                category: ToolCategory::List,
                label: SafeText::new("label", format!("List step {i}")).unwrap(),
                input_summary: None,
                output_summary: None,
                locations: BoundedVec::default(),
                command_activity: Default::default(),
                execution: ToolExecution::default(),
            },
        });
    }
    turns.push(ChildTurn {
        id: "ct-25".into(),
        status: "running".into(),
        items: items_25,
    });
    ChildTranscriptSnapshot {
        child_thread_id: "child-1".into(),
        parent_thread_id: "parent-1".into(),
        retention_limited: false,
        turns,
    }
}

struct TestWorkspace {
    base: PathBuf,
    state: gpui::Entity<WorkbenchState>,
    pid: String,
    chat_a: String,
    chat_b: String,
    mid_a: String,
    mid_b: String,
}

fn setup_workspace(cx: &mut TestAppContext) -> TestWorkspace {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui::shell::register_keybindings(cx);
    });
    let base = std::env::temp_dir().join(format!("sage-w31-{}", Uuid::new_v4()));
    let (profile, repo) = (base.join("profile"), base.join("repo"));
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::write(
        repo.join("src/sample.rs"),
        "fn line_1() {}\nfn line_2() {}\nfn line_3() {}\nfn line_4() {}\n",
    )
    .unwrap();
    let rt = BackendRuntime::open_in(profile).unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let chat_a = rt.create_chat(&proj.id).unwrap();
    let chat_b = rt.create_chat(&proj.id).unwrap();
    let (loaded_a, mid_a) =
        seed_long_chat_page(&rt, &proj.id, &chat_a, "Rust File And Folder Analysis");
    let (loaded_b, mid_b) = seed_long_chat_page(&rt, &proj.id, &chat_b, "Secondary Split Thread");
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt);
        s.window_mode = WorkbenchWindowMode::Agent;
        s.active_project = Some(proj.clone());
        s.active_chat_id = Some(chat_a.clone());
        s.sidebar_collapsed = true;
        s.chat_pages.insert(chat_a.clone(), loaded_a);
        s.chat_pages.insert(chat_b.clone(), loaded_b);
        s
    });
    TestWorkspace {
        base,
        state,
        pid: proj.id,
        chat_a,
        chat_b,
        mid_a,
        mid_b,
    }
}

#[gpui::test]
fn f2_subagent_paging_nested_click_keys_and_real_scroll_restore(cx: &mut TestAppContext) {
    assert_eq!(MAX_INLINE_SUBAGENT_CRUMBS, 3);
    assert_eq!(compute_breadcrumb_crumbs(1), (None, vec![0]));
    assert_eq!(compute_breadcrumb_crumbs(3), (None, vec![0, 1, 2]));
    assert_eq!(compute_breadcrumb_crumbs(4), (Some(0..2), vec![2, 3]));
    assert_eq!(compute_breadcrumb_crumbs(5), (Some(0..3), vec![3, 4]));

    // U1: 25 turns + a 300-item turn project completely with zero silent drops.
    let large_snap = build_large_child_snapshot();
    let projected = project_child_transcript_chunks(&large_snap, "parent-chat");
    assert_eq!(projected.skipped_items, 0);
    // 24 single-item turns (24 chunks) + turn 25's 300 items split into 2 chunks (256 + 44) = 26 chunks.
    assert_eq!(
        projected.chunks.len(),
        26,
        "all 25 child turns (with turn 25 split into 2 bounded 256-item chunks) must project"
    );
    let total_items: usize = projected
        .chunks
        .iter()
        .map(|(_, proj)| proj.items.as_slice().len())
        .sum();
    assert_eq!(
        total_items,
        24 + 300,
        "all 324 items across all 25 turns must project"
    );

    let ws = setup_workspace(cx);
    let st_win = ws.state.clone();
    let (_host, vcx) = cx.add_window_view(move |w, cx| Wave31Host {
        view: cx.new(|cx| WorkbenchView::new(st_win, w, cx)),
        width: 1280.0,
    });
    draw_settle(vcx);

    // U4: real upward wheel scroll on parent chat (no synthetic ChatScrollMemory::record).
    let turn_sel = static_sel(format!("turn-row-{}", ws.mid_a));
    let initial_y = vcx.debug_bounds(turn_sel).map(|b| f32::from(b.origin.y));
    wheel_selector_up(vcx, "chat-scope-primary", 4, 140.0);
    let scrolled_y = f32::from(
        vcx.debug_bounds(turn_sel)
            .expect("mid turn visible after scroll")
            .origin
            .y,
    );
    assert!(
        initial_y.is_none_or(|iy| (scrolled_y - iy).abs() > 20.0),
        "U4: wheeling up must actually move rendered turn position (before={initial_y:?}, after={scrolled_y})"
    );

    ws.state.update(vcx, |s, cx| {
        s.open_subagent_transcript(
            SubagentTranscriptRequest {
                parent_chat_id: ws.chat_a.clone(),
                item_id: "item-sub-1".into(),
                child_thread_id: "child-1".into(),
                role_label: "App RS File Counter".into(),
                identity: sage_ui_model::SubagentIdentity {
                    harness_id: Some("claude-code-sdk".into()),
                    mark: sage_ui_model::HarnessMark::Brand(HarnessBrand::Claude),
                    harness_display_name: "Claude Code".into(),
                    model_id: None,
                    model_display_name: None,
                    effort: None,
                    source: sage_ui_model::IdentitySource::Inherited,
                    origin: sage_ui_model::SubagentOrigin::Native,
                },
                ui_state: sage_ui_model::SubagentUiState::Completed,
                state_reason: None,
                stalled: false,
            },
            cx,
        );
        if let Some(frame) = s.subagent_stack.last_mut() {
            frame.loading = false;
            frame.error = None;
            frame.snapshot = Some(large_snap.clone());
            frame.snapshot_rev = frame.snapshot_rev.wrapping_add(1);
        }
    });
    draw_settle(vcx);

    ws.state.read_with(vcx, |s, _| {
        let frame = s.subagent_stack.last().expect("subagent frame pushed");
        assert_eq!(
            frame.identity.harness_id.as_deref(),
            Some("claude-code-sdk")
        );
        assert_eq!(
            frame.identity.mark,
            sage_ui_model::HarnessMark::Brand(HarnessBrand::Claude)
        );
    });
    assert!(vcx.debug_bounds("hdr-crumb-chat-primary").is_none());
    assert!(vcx.debug_bounds("subagent-heading").is_some());
    assert!(
        vcx.debug_bounds("hdr-crumb-sub-primary-0").is_some(),
        "R3: depth-1 subagent crumb must render"
    );
    assert!(vcx.debug_bounds("subagent-transcript-scroll").is_some());
    assert!(
        vcx.debug_bounds("subagent-load-earlier").is_some(),
        "U1: 25-turn child must initially window to {SUBAGENT_PAGE_TURNS} turns with Load earlier button"
    );

    // U2: physically clicking a nested Collaboration row inside a read-only subagent must be a no-op.
    let nested_sel = static_sel(format!(
        "sub-col-primary-{}",
        projected.chunks[24].1.items.as_slice()[0].id.as_str()
    ));
    click_selector(vcx, nested_sel);
    ws.state.read_with(vcx, |s, _| {
        assert_eq!(
            s.subagent_stack.len(),
            1,
            "U2: nested click must not push broken frame"
        );
        assert!(s.subagent_stack[0].error.is_none());
    });

    // U1: clicking "Load earlier turns" loads the remaining 5 turns (all 25 visible).
    click_selector(vcx, "subagent-load-earlier");
    assert!(
        vcx.debug_bounds("subagent-load-earlier").is_none(),
        "U1: Load earlier button must clear once all 25 turns are loaded"
    );
    let first_turn_sel = static_sel(format!(
        "sub-turn-row-{}",
        projected.chunks[0].1.id.as_str()
    ));
    assert!(
        vcx.debug_bounds(first_turn_sel).is_some(),
        "U1: turn 1 of 25 must mount after loading earlier page"
    );

    // Push 3 more levels (total 4) -> overflow "…" appears.
    for (idx, (child_id, role, brand)) in [
        ("child-2", "AST Scanner", HarnessBrand::Codex),
        ("child-3", "Symbol Indexer", HarnessBrand::Antigravity),
        ("child-4", "Leaf Verifier", HarnessBrand::Claude),
    ]
    .into_iter()
    .enumerate()
    {
        ws.state.update(vcx, |s, cx| {
            s.open_subagent_transcript(
                SubagentTranscriptRequest {
                    parent_chat_id: ws.chat_a.clone(),
                    item_id: format!("item-sub-{}", idx + 2),
                    child_thread_id: child_id.into(),
                    role_label: role.into(),
                    identity: sage_ui_model::SubagentIdentity {
                        harness_id: None,
                        mark: sage_ui_model::HarnessMark::Brand(brand),
                        harness_display_name: "Agent".into(),
                        model_id: None,
                        model_display_name: None,
                        effort: None,
                        source: sage_ui_model::IdentitySource::Inherited,
                        origin: sage_ui_model::SubagentOrigin::Native,
                    },
                    ui_state: sage_ui_model::SubagentUiState::Completed,
                    state_reason: None,
                    stalled: false,
                },
                cx,
            );
        });
    }
    draw_settle(vcx);
    assert!(vcx.debug_bounds("hdr-crumb-overflow-primary").is_some());

    // U4: real Escape keystroke pops 4 -> 3; real Alt+Left keystroke pops 3 -> 2.
    vcx.simulate_keystrokes("escape");
    draw_settle(vcx);
    assert_eq!(
        ws.state.read_with(vcx, |s, _| s.subagent_stack.len()),
        3,
        "U4: Escape keystroke must pop one subagent level"
    );
    vcx.simulate_keystrokes("alt-left");
    draw_settle(vcx);
    assert_eq!(
        ws.state.read_with(vcx, |s, _| s.subagent_stack.len()),
        2,
        "U4: Alt+Left keystroke must pop one subagent level"
    );

    // U4: physically clicking the chat crumb returns to depth 0 and restores REAL rendered scroll.
    click_selector(vcx, "hdr-crumb-chat-primary");
    assert!(ws.state.read_with(vcx, |s, _| s.subagent_stack.is_empty()));
    let restored_y = f32::from(
        vcx.debug_bounds(turn_sel)
            .expect("mid turn visible after returning via chat crumb")
            .origin
            .y,
    );
    assert!(
        (restored_y - scrolled_y).abs() <= 4.0,
        "U4: real rendered turn-row y must match before={scrolled_y}, got {restored_y}"
    );
    let _ = std::fs::remove_dir_all(&ws.base);
}

#[gpui::test]
fn f1_file_links_back_click_alt_left_real_scroll_and_context_menus(cx: &mut TestAppContext) {
    let ws = setup_workspace(cx);
    ws.state.update(cx, |s, cx| {
        s.split_chats = Some(sage_domain::chat::AgentChatSplit {
            project_id: ws.pid.clone(),
            primary_chat_id: ws.chat_a.clone(),
            secondary_chat_id: ws.chat_b.clone(),
            split_percent: 50,
        });
        s.active_chat_id = Some(ws.chat_b.clone());
        cx.notify();
    });

    let st_win = ws.state.clone();
    let (_host, vcx) = cx.add_window_view(move |w, cx| Wave31Host {
        view: cx.new(|cx| WorkbenchView::new(st_win, w, cx)),
        width: 1280.0,
    });
    draw_settle(vcx);

    // U4: scroll secondary pane with real wheel events and record real turn-row y.
    let turn_sel_b = static_sel(format!("turn-row-{}", ws.mid_b));
    let initial_y = vcx.debug_bounds(turn_sel_b).map(|b| f32::from(b.origin.y));
    wheel_selector_up(vcx, "chat-scope-secondary", 4, 140.0);
    let scrolled_y = f32::from(
        vcx.debug_bounds(turn_sel_b)
            .expect("secondary mid turn visible after scroll")
            .origin
            .y,
    );
    assert!(initial_y.is_none_or(|iy| (scrolled_y - iy).abs() > 20.0));

    vcx.update(|_, cx| {
        handle_markdown_link_click("src/sample.rs#L3", &ws.state, cx);
    });
    draw_settle(vcx);

    ws.state.read_with(vcx, |s, _| {
        assert_eq!(s.window_mode, WorkbenchWindowMode::Editor);
        let tab = s
            .editor_tabs
            .iter()
            .find(|t| s.active_editor_tab_id.as_deref() == Some(t.id.as_str()))
            .expect("active File tab");
        assert!(matches!(
            &tab.kind,
            EditorTabKind::File { resource, .. } if resource.relative_path == "src/sample.rs"
        ));
        let origin = s.editor_origin.as_ref().expect("origin chat");
        assert_eq!(origin.chat_id, ws.chat_b);
        assert_eq!(origin.chat_title, "Secondary Split Thread");
        assert!(
            origin.scroll_y.is_some_and(|y| y < -1.0),
            "R3: origin must record non-zero saved scroll_y (got {:?})",
            origin.scroll_y
        );
    });

    let back_b = vcx.debug_bounds("editor-back-to-chat").expect("BackButton");
    let icon_b = vcx.debug_bounds("editor-back-to-chat-icon").expect("icon");
    let label_b = vcx
        .debug_bounds("editor-back-to-chat-label")
        .expect("label");
    assert!((f32::from(back_b.size.height) - 28.0).abs() <= 0.5);
    assert!((f32::from(icon_b.center().y) - f32::from(label_b.center().y)).abs() <= 0.5);

    // U7: right-click Editor File tab opens context menu with Open externally & Reveal in folder.
    right_click_selector(vcx, "editor-tab-left-0");
    assert!(
        vcx.debug_bounds("file-ctx-open-external").is_some(),
        "U7: Editor File tab context menu must offer Open externally"
    );
    assert!(
        vcx.debug_bounds("file-ctx-reveal-folder").is_some(),
        "U7: Editor File tab context menu must offer Reveal in folder"
    );
    vcx.simulate_keystrokes("escape");
    draw_settle(vcx);
    assert!(vcx.debug_bounds("file-ctx-open-external").is_none());

    // U4: physically clicking editor-back-to-chat returns to Agent, same split, same REAL scroll.
    click_selector(vcx, "editor-back-to-chat");
    ws.state.read_with(vcx, |s, _| {
        assert_eq!(s.window_mode, WorkbenchWindowMode::Agent);
        assert_eq!(s.active_chat_id.as_deref(), Some(ws.chat_b.as_str()));
        assert!(s.editor_origin.is_none());
        assert!(
            s.split_chats
                .as_ref()
                .is_some_and(|sp| sp.secondary_chat_id == ws.chat_b)
        );
    });
    let restored_y = f32::from(
        vcx.debug_bounds(turn_sel_b)
            .expect("secondary mid turn visible after BackButton click")
            .origin
            .y,
    );
    assert!(
        (restored_y - scrolled_y).abs() <= 4.0,
        "U4: BackButton click must restore real rendered scroll (before={scrolled_y}, got={restored_y})"
    );

    // U4: Alt+Left keystroke from Editor also returns to Agent chat.
    vcx.update(|_, cx| {
        handle_markdown_link_click("src/sample.rs", &ws.state, cx);
    });
    draw_settle(vcx);
    assert_eq!(
        ws.state.read_with(vcx, |s, _| s.window_mode),
        WorkbenchWindowMode::Editor
    );
    vcx.simulate_keystrokes("alt-left");
    draw_settle(vcx);
    assert_eq!(
        ws.state.read_with(vcx, |s, _| s.window_mode),
        WorkbenchWindowMode::Agent
    );

    // U7: right-click an Agent right-pane Files-tree row opens the same shared context menu.
    ws.state.update(vcx, |s, cx| {
        s.split_chats = None;
        s.open_right_pane_lens(RightPaneLens::Files, cx);
    });
    draw_settle(vcx);
    click_selector(vcx, "rp-tree-entry-src");
    right_click_selector(vcx, "rp-tree-entry-src/sample.rs");
    assert!(
        vcx.debug_bounds("file-ctx-open-external").is_some(),
        "U7: Files-tree row context menu must offer Open externally"
    );
    assert!(
        vcx.debug_bounds("file-ctx-reveal-folder").is_some(),
        "U7: Files-tree row context menu must offer Reveal in folder"
    );

    // R1: clicking "Open in Editor" from the Changes toolbar enters the Editor review session.
    ws.state.update(vcx, |s, cx| {
        let root_id = s
            .active_project
            .as_ref()
            .and_then(|p| p.roots.first())
            .map(|r| r.id.clone())
            .expect("project root id");
        if let Some(loaded) = s.chat_pages.get_mut(&ws.chat_b)
            && let Some(turn) = loaded.page.turns.as_slice().first().cloned()
        {
            let mut items = turn.items.as_slice().to_vec();
            items.push(ItemProjection {
                id: SageItemId::parse(Uuid::new_v4().to_string()).unwrap(),
                project_id: loaded.page.project_id.clone(),
                chat_id: loaded.page.chat_id.clone(),
                session_id: turn.session_id.clone(),
                turn_id: turn.id.clone(),
                runtime_epoch: turn.runtime_epoch,
                ordinal: 2,
                origin: ItemOrigin::Primary,
                activity_id: None,
                lifecycle: ItemLifecycle::Completed,
                revision: EntityRevision::new(1).unwrap(),
                created_at: turn.created_at + 10,
                updated_at: turn.updated_at,
                terminal_at: turn.terminal_at,
                tool_state: None,
                content: ItemContent::FileChangeDiff {
                    changes: BoundedVec::new(
                        "changes",
                        vec![sage_acp_store::FileChangeProjection {
                            resource: sage_acp_protocol::intent::SafeResourceLocation::Resource {
                                resource: sage_acp_protocol::intent::SafeResourceRef::new(
                                    sage_acp_protocol::contract::SageRootId::parse(root_id.clone())
                                        .unwrap(),
                                    "src/sample.rs",
                                )
                                .unwrap(),
                            },
                            operation: sage_acp_store::FileOperation::Updated,
                            by_command: false,
                            original_resource: None,
                            summary: SafeText::new("summary", "").unwrap(),
                            additions: Some(2),
                            deletions: Some(1),
                            pair_state: sage_acp_store::FilePairState::Unavailable,
                            snapshot_revision: 0,
                            old_bytes: None,
                            new_bytes: None,
                            content_digest: None,
                        }],
                    )
                    .unwrap(),
                    truncated: false,
                },
            });
            let mut turns = loaded.page.turns.as_slice().to_vec();
            turns[0].items = BoundedVec::new("items", items).unwrap();
            loaded.page.turns = BoundedVec::new("turns", turns).unwrap();
            loaded.view = loaded.cache.apply_page(&loaded.page).clone();
        }
        let mut root_status =
            sage_domain::repository::RootRepositoryStatus::unavailable(root_id.clone(), "");
        root_status.state = "ready".into();
        root_status.branch = Some("main".into());
        root_status.changes = vec![sage_domain::repository::FileChange {
            resource: sage_domain::resource::ResourceRef {
                root_id,
                relative_path: "src/sample.rs".into(),
            },
            original_resource: None,
            index_status: "unmodified".into(),
            worktree_status: "modified".into(),
            additions: Some(2),
            deletions: Some(1),
            blob_hash: None,
            by_command: false,
        }];
        s.repositories.roots = vec![root_status];
        s.open_right_pane_lens(RightPaneLens::Changes, cx);
    });
    draw_settle(vcx);
    click_selector(vcx, "rp-open-in-editor");
    ws.state.read_with(vcx, |s, _| {
        assert_eq!(s.window_mode, WorkbenchWindowMode::Editor);
        assert!(
            s.editor_review.session.is_some(),
            "R1: clicking Open in Editor from Changes must activate the Editor review session"
        );
        let tab = s
            .editor_tabs
            .iter()
            .find(|t| s.active_editor_tab_id.as_deref() == Some(t.id.as_str()))
            .expect("active Review tab");
        assert!(matches!(tab.kind, EditorTabKind::Review { .. }));
    });
    draw_settle(vcx);
    let active_kind = |vcx: &mut gpui::VisualTestContext| {
        ws.state.read_with(vcx, |s, _| {
            let mut tabs = s.editor_tabs.iter();
            let tab = tabs.find(|t| s.active_editor_tab_id.as_ref() == Some(&t.id));
            tab.map(|tab| tab.kind.clone())
        })
    };
    click_selector(vcx, "review-open-file");
    draw_settle(vcx);
    assert!(matches!(active_kind(vcx), Some(EditorTabKind::File { .. })));
    assert!(vcx.debug_bounds("review-bar").is_none(), "only on its tab");
    click_selector(vcx, "editor-tab-left-1");
    draw_settle(vcx);
    click_selector(vcx, "review-done");
    draw_settle(vcx);
    assert!(matches!(active_kind(vcx), Some(EditorTabKind::File { .. })));
    assert!(vcx.debug_bounds("review-bar").is_none());
    click_selector(vcx, "editor-back-to-chat");

    // Entering Editor mode directly shows NO Back-to-chat control.
    ws.state.update(vcx, |s, cx| {
        s.set_window_mode(WorkbenchWindowMode::Editor, cx);
    });
    draw_settle(vcx);
    assert!(vcx.debug_bounds("editor-back-to-chat").is_none());
    let _ = std::fs::remove_dir_all(&ws.base);
}

#[gpui::test]
fn the_chat_of_a_file_stands_beside_the_code_and_keeps_its_place(cx: &mut TestAppContext) {
    let ws = setup_workspace(cx);
    let roots = |s: &WorkbenchState, _: &_| s.active_project.as_ref().unwrap().roots.clone();
    let file = sage_domain::resource::ResourceRef {
        root_id: ws.state.read_with(cx, roots)[0].id.clone(),
        relative_path: "src/sample.rs".into(),
    };
    ws.state.update(cx, |s, cx| {
        let chat = Some(ws.chat_a.clone());
        s.enter_editor_review_for_file_in_chat(chat, None, file.clone(), cx);
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.select_chat(ws.chat_b.clone(), cx);
    });
    let state = ws.state.clone();
    let (_host, vcx) = cx.add_window_view(move |w, cx| Wave31Host {
        view: cx.new(|cx| WorkbenchView::new(state, w, cx)),
        width: 1280.0,
    });
    draw_settle(vcx);
    vcx.update(|_, cx| handle_markdown_link_click("src/sample.rs", &ws.state, cx));
    draw_settle(vcx);
    let draft = |vcx: &VisualTestContext| {
        ws.state
            .read_with(vcx, |s, _| s.composer_drafts.get(&ws.chat_b).cloned())
    };
    assert!(vcx.debug_bounds("editor-chat").is_none());

    vcx.simulate_keystrokes("ctrl-alt-b");
    draw_settle(vcx);
    let chat = vcx.debug_bounds("editor-chat").expect("docked chat");
    assert!(vcx.debug_bounds("chat-scope-editor").is_some() && chat.size.width == px(340.0));
    vcx.simulate_input("why this");
    draw_settle(vcx);
    assert_eq!(draft(vcx).as_deref(), Some("why this"));

    ws.state.update(vcx, |s, cx| {
        s.set_editor_chat_mode(EditorChatPopoverMode::Pill, cx);
    });
    draw_settle(vcx);
    assert!(vcx.debug_bounds("editor-chat").is_none());
    click_selector(vcx, "rev-pill-expand");
    assert_eq!(vcx.debug_bounds("editor-chat"), Some(chat));

    ws.state.update(vcx, |s, cx| {
        s.open_right_pane_lens(RightPaneLens::Changes, cx);
    });
    draw_settle(vcx);
    assert!(vcx.debug_bounds("chat-pane-primary").is_some());
    vcx.simulate_keystrokes("alt-left");
    draw_settle(vcx);
    assert_eq!(vcx.debug_bounds("editor-chat"), Some(chat));

    vcx.simulate_keystrokes("ctrl-alt-b");
    draw_settle(vcx);
    vcx.simulate_input("x");
    draw_settle(vcx);
    assert_eq!(draft(vcx).as_deref(), Some("why this"));

    vcx.simulate_resize(size(px(800.0), px(720.0)));
    vcx.simulate_keystrokes("ctrl-alt-b");
    draw_settle(vcx);
    assert!(vcx.debug_bounds("editor-chat").is_some());
    assert!(ws.state.read_with(vcx, |s, _| s.sidebar_collapsed));
    vcx.simulate_keystrokes("ctrl-b");
    draw_settle(vcx);
    assert!(vcx.debug_bounds("editor-chat").is_none());
    vcx.simulate_resize(size(px(1280.0), px(720.0)));
    draw_settle(vcx);
    assert_eq!(vcx.debug_bounds("editor-chat"), Some(chat));
    vcx.simulate_resize(size(px(900.0), px(720.0)));
    draw_settle(vcx);
    assert!(
        vcx.debug_bounds("editor-chat").is_none(),
        "room for the code"
    );

    vcx.simulate_resize(size(px(1280.0), px(720.0)));
    draw_settle(vcx);
    vcx.simulate_keystrokes("ctrl-alt-b ctrl-alt-b");
    draw_settle(vcx);
    vcx.simulate_resize(size(px(800.0), px(720.0)));
    draw_settle(vcx);
    vcx.simulate_input("?");
    draw_settle(vcx);
    assert_eq!(draft(vcx).as_deref(), Some("why this?"), "still writing");
    vcx.simulate_keystrokes("ctrl-j");
    draw_settle(vcx);
    assert!(vcx.debug_bounds("editor-chat").is_none(), "the panel shows");
    vcx.simulate_keystrokes("ctrl-j ctrl-alt-b");
    draw_settle(vcx);
    assert!(vcx.debug_bounds("editor-chat").is_some());
    vcx.update(|_, cx| handle_markdown_link_click("src/sample.rs", &ws.state, cx));
    draw_settle(vcx);
    assert!(vcx.debug_bounds("editor-chat").is_none(), "the file shows");
    vcx.simulate_resize(size(px(1280.0), px(720.0)));
    draw_settle(vcx);
    assert_eq!(vcx.debug_bounds("editor-chat"), Some(chat));
    assert!(!ws.state.read_with(vcx, |s, _| s.sidebar_collapsed));
    ws.state.update(vcx, |s, cx| {
        s.set_editor_chat_mode(EditorChatPopoverMode::Pill, cx);
        s.add_file_to_editor_chat(&file, cx);
    });
    draw_settle(vcx);
    assert_eq!(draft(vcx).as_deref(), Some("why this? @src/sample.rs "));
    let shared = ws.base.join("shared folder");
    std::fs::create_dir_all(&shared).unwrap();
    ws.state.update(vcx, |s, cx| {
        let project = s.active_project.as_ref().unwrap().id.clone();
        let project = s.runtime.add_project_root(&project, &shared).unwrap();
        let mut file = file.clone();
        file.root_id = project.roots[1].id.clone();
        s.active_project = Some(project);
        s.add_file_to_editor_chat(&file, cx);
    });
    let both = "why this? @src/sample.rs @\"shared folder:src/sample.rs\" ";
    assert_eq!(draft(vcx).as_deref(), Some(both));
    assert_eq!(vcx.debug_bounds("editor-chat"), Some(chat));
    ws.state.update(vcx, |s, cx| {
        s.set_editor_chat_mode(EditorChatPopoverMode::Floating, cx);
        s.overlay = Some(ActiveOverlay::CustomizeLayout);
        cx.notify();
    });
    draw_settle(vcx);
    vcx.simulate_input("chat");
    let chat_mode = |s: &WorkbenchState, _: &_| s.editor_chat().map(|(_, mode)| mode);
    for mode in [EditorChatPopoverMode::Closed, EditorChatPopoverMode::Docked].map(Some) {
        vcx.simulate_keystrokes("down enter");
        draw_settle(vcx);
        assert_eq!(ws.state.read_with(vcx, chat_mode), mode);
    }
    vcx.simulate_input("x");
    assert_eq!(
        draft(vcx).as_deref(),
        Some(both),
        "the list has the keyboard"
    );
    vcx.simulate_keystrokes("escape");
    draw_settle(vcx);

    vcx.simulate_resize(size(px(800.0), px(720.0)));
    ws.state.update(vcx, |s, cx| {
        s.enter_editor_review_for_file_in_chat(Some(ws.chat_b.clone()), None, file.clone(), cx);
        s.set_editor_chat_mode(EditorChatPopoverMode::Docked, cx);
        s.close_editor_tab(EditorTab::REVIEW_ID, cx);
    });
    draw_settle(vcx);
    vcx.update(|_, cx| handle_markdown_link_click("src/sample.rs", &ws.state, cx));
    draw_settle(vcx);
    assert!(vcx.debug_bounds("editor-chat").is_none());
    let is_in_review = |s: &WorkbenchState, _: &_| s.editor_review.session.is_some();
    assert!(ws.state.read_with(vcx, is_in_review), "only stepped aside");
    let _ = std::fs::remove_dir_all(&ws.base);
}

#[gpui::test]
fn u5_narrow_360px_breadcrumb_and_u7_external_open_safety(cx: &mut TestAppContext) {
    // R2/U7 fail-closed safety table: small DENY-by-default document & media allow-list;
    // reject all scripts/code/executables/macros/UNC/traversal.
    for safe in [
        r"D:\repo\README.md",
        r"D:\repo\notes.txt",
        r"D:\repo\diagram.png",
        r"D:\repo\spec.pdf",
        r"D:\repo\data.csv",
        r"D:\repo\report.docx",
        r"D:\repo\demo.mp4",
        r"D:\repo\voice.mp3",
    ] {
        assert!(
            is_safe_external_open_path(Path::new(safe)),
            "safe document/media file must be allowed: {safe}"
        );
    }
    for blocked in [
        r"D:\repo\script.rb",
        r"D:\repo\script.py",
        r"D:\repo\script.pyw",
        r"D:\repo\script.pl",
        r"D:\repo\index.php",
        r"D:\repo\init.lua",
        r"D:\repo\deploy.ps1",
        r"D:\repo\evil.vbs",
        r"D:\repo\app.js",
        r"D:\repo\app.jse",
        r"D:\repo\job.wsf",
        r"D:\repo\app.hta",
        r"D:\repo\build.cmd",
        r"D:\repo\build.bat",
        r"D:\repo\run.exe",
        r"D:\repo\legacy.com",
        r"D:\repo\setup.msi",
        r"D:\repo\shortcut.lnk",
        r"D:\repo\site.url",
        r"D:\repo\saver.scr",
        r"D:\repo\panel.cpl",
        r"D:\repo\tool.jar",
        r"D:\repo\keys.reg",
        r"D:\repo\run.sh",
        r"D:\repo\src\main.rs",
        r"D:\repo\hook.dll",
        r"D:\repo\macro.docm",
        r"D:\repo\sheet.xlsm",
        r"D:\repo\deck.pptm",
        r"D:\repo\pkg.msix",
        r"\\evil-server\share\notes.txt",
        r"//evil-server/share/notes.txt",
        r"D:\repo\..\escape.txt",
    ] {
        assert!(
            !is_safe_external_open_path(Path::new(blocked)),
            "unsafe path must be blocked: {blocked}"
        );
    }
    // R2: reveal_local_path rejects invalid/UNC/relative/quoted/control paths without spawning.
    for bad_reveal in [
        r"relative\notes.txt",
        r"\\evil-server\share\notes.txt",
        r"//evil-server/share/notes.txt",
        "D:\\repo\\bad\"quote.txt",
        "D:\\repo\\bad\nline.txt",
    ] {
        assert!(
            sage_acp_core::reveal_local_path(Path::new(bad_reveal)).is_err(),
            "R2: reveal_local_path must reject {bad_reveal:?}"
        );
    }

    // U5: at 360px pane width with 3 subagent levels, project collapses to icon and trail never
    // overlaps the Find header button.
    let ws = setup_workspace(cx);
    // P3-12: project root itself resolves cleanly for Reveal in folder (`allow_root = true`).
    let (resolved_root, _) = ws
        .state
        .read_with(cx, |s, _| {
            let root_id = s.active_project.as_ref().unwrap().roots[0].id.clone();
            let root_ref = sage_domain::resource::ResourceRef {
                root_id,
                relative_path: String::new(),
            };
            s.runtime
                .resolve_resource_path_checked(&ws.pid, &root_ref, true)
        })
        .expect("P3-12: project root must resolve when allow_root=true");
    assert!(resolved_root.is_dir());
    let st_win = ws.state.clone();
    let (_host, vcx) = cx.add_window_view(move |w, cx| Wave31Host {
        view: cx.new(|cx| WorkbenchView::new(st_win, w, cx)),
        width: 408.0, // 48px icon rail + 360px chat pane
    });
    for (idx, role) in [
        "Long Architecture Auditor",
        "Workspace Dependency Inspector",
        "Final Verification Runner",
    ]
    .into_iter()
    .enumerate()
    {
        ws.state.update(vcx, |s, cx| {
            s.open_subagent_transcript(
                SubagentTranscriptRequest {
                    parent_chat_id: ws.chat_a.clone(),
                    item_id: format!("u5-sub-{idx}"),
                    child_thread_id: format!("u5-child-{idx}"),
                    role_label: role.into(),
                    identity: sage_ui_model::SubagentIdentity {
                        harness_id: None,
                        mark: sage_ui_model::HarnessMark::Brand(HarnessBrand::Codex),
                        harness_display_name: "Codex".into(),
                        model_id: None,
                        model_display_name: None,
                        effort: None,
                        source: sage_ui_model::IdentitySource::Inherited,
                        origin: sage_ui_model::SubagentOrigin::Native,
                    },
                    ui_state: sage_ui_model::SubagentUiState::Completed,
                    state_reason: None,
                    stalled: false,
                },
                cx,
            );
        });
    }
    draw_settle(vcx);

    let trail = vcx
        .debug_bounds("hdr-crumb-trail-primary")
        .expect("U5: breadcrumb trail bounds");
    let find_btn = vcx
        .debug_bounds("hdr-chat-find-primary")
        .expect("U5: header Find button bounds");
    assert!(
        f32::from(trail.origin.x + trail.size.width) <= f32::from(find_btn.origin.x) + 0.5,
        "U5: breadcrumb trail ({:?}) must clip before Find button ({:?})",
        trail,
        find_btn
    );
    assert!(
        vcx.debug_bounds("hdr-crumb-project-label-primary")
            .is_none(),
        "U5: project crumb must collapse to its Folder icon at 360px pane width"
    );
    let _ = std::fs::remove_dir_all(&ws.base);
}

#[test]
fn wave31_rule8_deletions_and_back_button_single_source_policy() {
    let src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for deleted in [
        "agent/right_pane/file_peek.rs",
        "agent/right_pane/file_peek_body.rs",
        "agent/right_pane/file_peek_menus.rs",
    ] {
        assert!(
            !src_root.join(deleted).exists(),
            "Rule 8: obsolete file viewer module {deleted} must be deleted"
        );
    }

    let forbidden = [
        "FilePeekContent",
        "peek_file_in_right_pane",
        "RightPaneLens::File,",
        "RightPaneLens::File =>",
        "RightPaneLens::File)",
        "resolve_workspace_resource_path",
        "RightPaneLens::Preview",
        "pending_preview_url",
        "LOCAL_PRESETS",
        "close_subagent_transcript",
        "active_subagent(",
        "clear_chat(",
        "split_secondary",
        "fpeek-",
        "show_artifact_count",
        "version_badge",
        "subagent-back-top",
        "subagent-back-foot",
        "Subagent transcript · Read-only",
        "MAX_BROWSER_TABS =",
        "schedule_browser_idle_sleep",
        "cancel_browser_idle_sleep",
        "BROWSER_IDLE_SLEEP_SECS",
        "fn open_preview_url(",
    ];
    let allowed_left_icon_files = [
        "back_button.rs",
        "agent/chat_pane/header.rs",
        "browser/toolbar.rs",
        "shell/titlebar_parts.rs",
        "editor/code_tab_find.rs",
        "editor/review_bar.rs",
        "settings/data_ops.rs",
        "shell/lightbox.rs",
        "surface/thread_menu.rs",
        "surface/threads/toolbar.rs",
    ];

    let mut stack = vec![src_root.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read src dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let rel = path
                .strip_prefix(&src_root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let text = std::fs::read_to_string(&path).expect("read rust file");
            for pat in forbidden {
                assert!(
                    !text.contains(pat),
                    "Rule 8 violation: {rel} still contains superseded symbol `{pat}`"
                );
            }
            if (text.contains("IconName::ChevronLeft") || text.contains("IconName::ArrowLeft"))
                && !allowed_left_icon_files.contains(&rel.as_str())
            {
                panic!(
                    "BackButton policy violation: {rel} uses IconName::ChevronLeft/ArrowLeft directly instead of crate::back_button::BackButton"
                );
            }
        }
    }
}

fn relative_luminance(c: gpui::Hsla) -> f32 {
    let rgb = c.to_rgb();
    let lin = |ch: f32| {
        if ch <= 0.03928 {
            ch / 12.92
        } else {
            ((ch + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(rgb.r) + 0.7152 * lin(rgb.g) + 0.0722 * lin(rgb.b)
}

#[gpui::test]
fn pr16b_monogram_aa_contrast_turn_binding_and_chat_switch_contracts(cx: &mut TestAppContext) {
    // M1/H1: every Blue-ramp monogram tint meets WCAG AA (>= 4.5:1) in Dark & Light with no green.
    for is_dark in [true, false] {
        for seed in 0..6u32 {
            let (bg, _border, fg) = sage_gpui::theme::monogram_tile_colors(seed, is_dark);
            assert!(
                (0.55..=0.70).contains(&bg.h),
                "seed {seed} hue {} escaped Sage Blue accent ramp",
                bg.h
            );
            let l1 = relative_luminance(fg);
            let l2 = relative_luminance(bg);
            let ratio = (l1.max(l2) + 0.05) / (l1.min(l2) + 0.05);
            assert!(
                ratio >= 4.5,
                "monogram contrast ratio {ratio:.2} < 4.5 (seed={seed}, is_dark={is_dark})"
            );
        }
    }

    // TS1 & D1: drive real WorkbenchState with composer != turn binding and chat switch to B.
    let ws = setup_workspace(cx);
    ws.state.update(cx, |s, cx| {
        // Seed a persisted running Antigravity Sage-run child on chat_b while chat_a is active.
        let created = sage_workbench_store::create_delegated_subthread(
            s.runtime.engine().database(),
            sage_workbench_store::CreateSubthreadInput {
                project_id: &ws.pid,
                parent_chat_id: &ws.chat_b,
                parent_turn_id: None,
                title: "Neon Review",
                initial_prompt: "Audit PR",
                role: "review",
                binding_id: Some("antigravity"),
                model_id: Some("gemini-4-neon"),
                effort: Some("high"),
                access_mode: "readOnly",
                workspace_mode: sage_workbench_store::WorkspaceMode::ReadOnly,
                wake_mode: sage_workbench_store::WakeMode::Always,
                wait_reason: None,
                client_request: None,
            },
            |_| "{}".into(),
        )
        .unwrap();
        let child_id = match created {
            sage_workbench_store::CreateSubthreadOutcome::Created(c) => c.child_chat_id,
            _ => panic!("expected Created"),
        };
        let _ = sage_workbench_store::transition_subthread_state(
            s.runtime.engine().database(),
            sage_workbench_store::TransitionRequest {
                project_id: &ws.pid,
                child_chat_id: &child_id,
                allowed_from: &[sage_workbench_store::SubthreadState::Queued],
                to_state: sage_workbench_store::SubthreadState::Running,
                state_reason: None,
                wait_reason: None,
                increment_settle_generation: false,
                progress_at_ms: Some(1_000),
            },
        )
        .unwrap();

        // TS1: seed real Codex + Claude sessions on chat_a (with current_session_id = Claude AND
        // composer selected_harness_id = Claude), then query with turn_session_id = Codex and
        // fallback_binding = None -> real turn session binding lookup wins (Codex).
        let codex_sid = SageAgentSessionId::parse("sess-codex-1").unwrap();
        let claude_sid = SageAgentSessionId::parse("sess-claude-2").unwrap();
        if let Some(loaded) = s.chat_pages.get_mut(&ws.chat_a) {
            let caps: sage_acp_protocol::intent::CapabilitySnapshotV1 = serde_json::from_str(
                r#"{"schemaVersion":1,"protocolVersion":"1","newSession":true,"resumeSession":true,"loadSession":false,"closeSession":false,"prompt":true,"cancel":true,"activeTurnSteer":false,"childConversationProjection":true,"childTranscriptRead":true,"collaborationEventProjection":true,"multiRootExtensionSchemaId":null,"modelCount":1,"configCount":0}"#,
            )
            .unwrap();
            let mk_sess = |id: SageAgentSessionId, ord: u64, binding: &str| {
                sage_acp_store::SessionProjection {
                    id,
                    ordinal: ord,
                    binding_id: sage_acp_protocol::intent::BindingId::new("bindingId", binding)
                        .unwrap(),
                    model_id: None,
                    state: sage_acp_protocol::lifecycle::SessionState::Ready,
                    residency: sage_acp_protocol::lifecycle::Residency::Cold,
                    runtime_epoch: None,
                    next_runtime_epoch: None,
                    capabilities: caps.clone(),
                    permission_requests: false,
                    revision: EntityRevision::new(1).unwrap(),
                    projection_revision: sage_acp_protocol::contract::ProjectionRevision::new(1)
                        .unwrap(),
                    legacy: false,
                }
            };
            loaded.page.sessions = BoundedVec::new(
                "sessions",
                vec![
                    mk_sess(codex_sid.clone(), 1, "codex"),
                    mk_sess(claude_sid.clone(), 2, "claude-code"),
                ],
            )
            .unwrap();
            loaded.page.current_session_id = Some(claude_sid);
        }
        s.selected_harness_id = Some("claude-code".into());
        let turn_identity = s.resolve_native_subagent_identity(
            Some(&ws.chat_a),
            Some(codex_sid.as_str()),
            None,
            Some("gpt-6.3-astra"),
            None,
        );
        assert_eq!(
            turn_identity.mark,
            sage_ui_model::HarnessMark::Brand(HarnessBrand::Codex)
        );

        // D1: switching to chat_b refreshes delegated subthreads and exposes Brand(Antigravity) + Running.
        s.select_chat(ws.chat_b.clone(), cx);
    });
    cx.run_until_parked();
    ws.state.read_with(cx, |s, _| {
        let rows = s.delegated_subthreads_for(&ws.chat_b);
        assert_eq!(
            rows.len(),
            1,
            "switching to chat_b must load its persisted child"
        );
        let id = s.resolve_sagerun_subagent_identity(&rows[0]);
        assert_eq!(
            id.mark,
            sage_ui_model::HarnessMark::Brand(HarnessBrand::Antigravity)
        );
        assert_eq!(
            sage_ui_model::SubagentUiState::from_sagerun(
                rows[0].state.as_str(),
                rows[0].wait_reason.map(|w| w.as_str()),
            ),
            sage_ui_model::SubagentUiState::Running
        );
    });

    // F1V: pending F1 spawn approval card stays rendered even when the turn's work block
    // (`sage_list_harnesses` + `sage_spawn_subthread`) is collapsed under ToolTurnDisplay::Collapsed.
    let f1_child_id = ws.state.update(cx, |s, cx| {
        let created = sage_workbench_store::create_delegated_subthread(
            s.runtime.engine().database(),
            sage_workbench_store::CreateSubthreadInput {
                project_id: &ws.pid,
                parent_chat_id: &ws.chat_b,
                parent_turn_id: None,
                title: "Pi Approval Child",
                initial_prompt: "Audit diff",
                role: "review",
                binding_id: Some("pi-rpc"),
                model_id: Some("pi-sonnet-4"),
                effort: None,
                access_mode: "readOnly",
                workspace_mode: sage_workbench_store::WorkspaceMode::ReadOnly,
                wake_mode: sage_workbench_store::WakeMode::Always,
                wait_reason: Some(sage_workbench_store::WaitReason::SpawnApproval),
                client_request: None,
            },
            |_| "{}".into(),
        )
        .unwrap();
        let cid = match created {
            sage_workbench_store::CreateSubthreadOutcome::Created(c) => c.child_chat_id,
            _ => panic!("expected Created"),
        };
        s.transcript_display.tool_turn_display = sage_workbench_store::ToolTurnDisplay::Collapsed;
        s.transcript_display.collapse_completed_tool_turns = true;
        if let Some(loaded) = s.chat_pages.get_mut(&ws.chat_b) {
            let sid = SageAgentSessionId::parse(Uuid::new_v4().to_string()).unwrap();
            let tid = SageTurnId::parse(Uuid::new_v4().to_string()).unwrap();
            let list_item = ItemProjection {
                id: SageItemId::parse(Uuid::new_v4().to_string()).unwrap(),
                project_id: loaded.page.project_id.clone(),
                chat_id: loaded.page.chat_id.clone(),
                session_id: sid.clone(),
                turn_id: tid.clone(),
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                ordinal: 1,
                origin: ItemOrigin::Primary,
                activity_id: None,
                lifecycle: ItemLifecycle::Completed,
                revision: EntityRevision::new(1).unwrap(),
                created_at: 20_000,
                updated_at: 21_000,
                terminal_at: Some(21_000),
                tool_state: Some(ToolState::Completed),
                content: ItemContent::ToolCall {
                    presentation: sage_acp_store::ToolPresentation::Mcp {
                        label: SafeText::new("label", "mcp__sage-agents__sage_list_harnesses")
                            .unwrap(),
                        server_label: SafeText::new("server", "sage-agents").unwrap(),
                        tool_label: SafeText::new("tool", "sage_list_harnesses").unwrap(),
                        display_title: None,
                        read_only: true,
                        progress: None,
                    },
                    input_summary: None,
                    output_summary: None,
                },
            };
            let spawn_item = ItemProjection {
                id: SageItemId::parse(Uuid::new_v4().to_string()).unwrap(),
                project_id: loaded.page.project_id.clone(),
                chat_id: loaded.page.chat_id.clone(),
                session_id: sid.clone(),
                turn_id: tid.clone(),
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                ordinal: 2,
                origin: ItemOrigin::Primary,
                activity_id: None,
                lifecycle: ItemLifecycle::Completed,
                revision: EntityRevision::new(1).unwrap(),
                created_at: 21_000,
                updated_at: 22_000,
                terminal_at: Some(22_000),
                tool_state: Some(ToolState::Completed),
                content: ItemContent::ToolCall {
                    presentation: sage_acp_store::ToolPresentation::Subagent {
                        label: SafeText::new("label", "Pi Approval Child").unwrap(),
                        activity_id: Some(
                            sage_acp_protocol::contract::SageActivityId::parse(cid.clone())
                                .unwrap(),
                        ),
                        task_lifecycle: None,
                        origin: sage_acp_store::SubagentPresentationOrigin::SageRun,
                    },
                    input_summary: None,
                    output_summary: None,
                },
            };
            let turn = TurnProjection {
                conversation_target: true,
                attached_context: Vec::new(),
                session_action: None,
                command: None,
                id: tid,
                session_id: sid,
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                ordinal: 99,
                state: TurnState::Completed,
                revision: EntityRevision::new(1).unwrap(),
                created_at: 20_000,
                updated_at: 22_000,
                terminal_at: Some(22_000),
                usage: None,
                terminal_reason: None,
                items: BoundedVec::new("items", vec![list_item, spawn_item]).unwrap(),
                activities: BoundedVec::default(),
                browser_operations: BoundedVec::default(),
                browser_operations_collapsed: 0,
                session_activities: Vec::new(),
            };
            loaded.page.turns = BoundedVec::new("turns", vec![turn]).unwrap();
            loaded.view = loaded.cache.apply_page(&loaded.page).clone();
        }
        s.refresh_delegated_subthreads(&ws.pid, &ws.chat_b);
        s.projection_revision = s.projection_revision.wrapping_add(1);
        cx.notify();
        cid
    });
    let st_win = ws.state.clone();
    let (_host, vcx) = cx.add_window_view(move |w, cx| Wave31Host {
        view: cx.new(|cx| WorkbenchView::new(st_win, w, cx)),
        width: 1280.0,
    });
    draw_settle(vcx);
    let card_sel = static_sel(format!("f1-spawn-card-{f1_child_id}"));
    assert!(
        vcx.debug_bounds(card_sel).is_some(),
        "F1V: pending spawn approval card must remain visible even when turn work is collapsed"
    );
    let _ = std::fs::remove_dir_all(&ws.base);
}
