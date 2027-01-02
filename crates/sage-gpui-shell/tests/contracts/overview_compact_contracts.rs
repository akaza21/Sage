use std::time::{Duration, Instant};

use crate::chat_turns::{loaded, turn};
use crate::project_with_chat::ProjectWithChat;
use gpui::{
    AppContext as _, Context, Entity, IntoElement, Modifiers, ParentElement as _, Render,
    Styled as _, TestAppContext, VisualTestContext, Window, div, point, px, size,
};
use sage_acp_protocol::contract::{BoundedVec, RequiredText, SafeText};
use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_protocol::intent::session_event::{
    SessionActivityState as Activity, SessionActivityView, SessionSurfaceView,
};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{ItemContent, PlanEntry, PlanEntryState, TextRole};
use sage_core::artifacts::{ArtifactKind, CreateArtifactInput};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::{HarnessDefinition, HarnessTransport, ModelOption};
use sage_domain::repository::RootRepositoryStatus;
use sage_gpui_chat::agent::transcript_format::collect_turn_file_changes;
use sage_gpui_core::runtime::{BackendEvent, BackendRuntime};
use sage_gpui_core::state::{
    ActiveOverlay, ArchivedUndo, EditorRailTab, RightPaneLens, SubagentTranscriptRequest,
    WorkbenchState,
};
use sage_gpui_shell::shell::WorkbenchView;
use sage_test_support::TestTempDir;
use sage_workbench_store::{AgentPanelPreferences, SubagentOpenTarget};

const CHANGES_FILES_AND_TERMINAL: usize = 3;

struct Host(Entity<WorkbenchView>);

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..4 {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        vcx.run_until_parked();
    }
}

fn is_shown(vcx: &mut VisualTestContext, selector: &str) -> bool {
    let selector: &'static str = Box::leak(selector.to_owned().into_boxed_str());
    vcx.debug_bounds(selector).is_some()
}

fn click(vcx: &mut VisualTestContext, selector: &str) {
    let selector: &'static str = Box::leak(selector.to_owned().into_boxed_str());
    let bounds = vcx.debug_bounds(selector).expect(selector);
    vcx.simulate_click(bounds.center(), Modifiers::default());
    settle(vcx);
}

fn release(vcx: &mut VisualTestContext, key: &'static str) {
    let keystroke = gpui::Keystroke::parse(key).unwrap();
    vcx.simulate_event(gpui::KeyUpEvent { keystroke });
    settle(vcx);
}

fn press_enter(vcx: &mut VisualTestContext) {
    vcx.simulate_keystrokes("enter");
    release(vcx, "enter");
}

fn tab(vcx: &mut VisualTestContext, times: usize) {
    for _ in 0..times {
        vcx.update(|w, cx| w.focus_next(cx));
        settle(vcx);
        release(vcx, "tab");
    }
}

fn advance(vcx: &mut VisualTestContext, time: Duration) {
    vcx.executor().advance_clock(time);
    settle(vcx);
}

fn is_in_terminal(vcx: &mut VisualTestContext) -> bool {
    vcx.update(|w, _| {
        w.context_stack()
            .iter()
            .any(|context| context.contains("Terminal"))
    })
}

struct Bench<'a> {
    rt: BackendRuntime,
    state: Entity<WorkbenchState>,
    project_id: String,
    chat: String,
    vcx: &'a mut VisualTestContext,
    _folder: TestTempDir,
}

impl Drop for Bench<'_> {
    fn drop(&mut self) {
        let _ = self.rt.engine().terminals().shutdown();
        self.rt.shutdown_background_workers();
    }
}

fn save_artifact(
    rt: &BackendRuntime,
    (project_id, chat_id): (&str, &str),
    id: &str,
    kind: ArtifactKind,
    now_ms: i64,
) {
    rt.upsert_chat_artifact(&CreateArtifactInput {
        id: id.into(),
        project_id: project_id.into(),
        chat_id: chat_id.into(),
        turn_id: None,
        title: id.into(),
        kind,
        language: None,
        summary: String::new(),
        content: "<html><body>Page</body></html>".into(),
        actionable: false,
        now_ms,
    })
    .unwrap();
}

fn open_workbench(cx: &mut TestAppContext, width: f32) -> Bench<'_> {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui_shell::shell::register_keybindings(cx);
    });
    let ProjectWithChat {
        folder,
        runtime: rt,
        project,
        chat,
    } = ProjectWithChat::new();
    let project_id = project.id.clone();
    let state = cx.new(|cx| {
        let mut s = WorkbenchState::new(rt.clone());
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.active_project = Some(project);
        s.sidebar_collapsed = true;
        s.select_chat(chat.clone(), cx);
        s
    });
    let shown = state.clone();
    let (_host, vcx) =
        cx.add_window_view(move |w, cx| Host(cx.new(|cx| WorkbenchView::new(shown, w, cx))));
    vcx.simulate_resize(size(px(width), px(760.0)));
    settle(vcx);
    Bench {
        rt,
        state,
        project_id,
        chat,
        vcx,
        _folder: folder,
    }
}

#[gpui::test]
fn overview_stays_open_under_the_chats_at_every_width(cx: &mut TestAppContext) {
    let bench = open_workbench(cx, 1280.0);
    let vcx = &mut *bench.vcx;
    vcx.simulate_keystrokes("ctrl-alt-o");
    settle(vcx);
    let pane = vcx.debug_bounds("chat-pane-primary").unwrap();
    vcx.simulate_click(pane.center(), Modifiers::default());
    settle(vcx);
    bench.state.update(vcx, |s, cx| {
        s.open_right_pane_lens(RightPaneLens::Changes, cx)
    });
    for width in [640.0, 1280.0] {
        vcx.simulate_resize(size(px(width), px(760.0)));
        settle(vcx);
        assert!(is_shown(vcx, "overview-panel"), "{width}");
    }
    click(vcx, "overview-heading");
    assert!(!is_shown(vcx, "overview-panel"));
}

#[gpui::test]
fn the_line_above_overview_drags_folds_and_survives_a_restart(cx: &mut TestAppContext) {
    let bench = open_workbench(cx, 1280.0);
    let (rt, state, vcx) = (&bench.rt, &bench.state, &mut *bench.vcx);
    vcx.simulate_keystrokes("ctrl-alt-o");
    settle(vcx);
    assert!(!state.read_with(vcx, |s, _| s.sidebar_collapsed));
    let height = |vcx: &mut VisualTestContext| {
        f32::from(vcx.debug_bounds("overview-panel").unwrap().size.height)
    };
    let half = height(vcx);

    let start = vcx
        .debug_bounds("splitter-agent-overview")
        .unwrap()
        .center();
    let end = start + point(px(0.0), px(-100.0));
    vcx.simulate_mouse_down(start, gpui::MouseButton::Left, Modifiers::default());
    for at in [start + point(px(0.0), px(-10.0)), end] {
        vcx.simulate_mouse_move(at, gpui::MouseButton::Left, Modifiers::default());
        settle(vcx);
    }
    vcx.simulate_mouse_up(end, gpui::MouseButton::Left, Modifiers::default());
    settle(vcx);
    let dragged = height(vcx);
    assert!((dragged - half - 100.0).abs() <= 2.0, "{half} -> {dragged}");
    state.read_with(vcx, |s, _| s.flush_layout_persistence());
    let saved = rt.settings().workbench_layout().unwrap().unwrap();
    let shown = state.read_with(vcx, |s, _| s.agent_overview_percent);
    assert_eq!(saved.agent_overview_percent, Some(f64::from(shown.round())));

    click(vcx, "splitter-agent-overview");
    assert!(vcx.debug_bounds("overview-panel").is_none());
    click(vcx, "overview-heading");
    assert!((height(vcx) - dragged).abs() <= 1.0);

    vcx.update(|window, cx| window.focus_prev(cx));
    vcx.simulate_keystrokes("down");
    settle(vcx);
    let lowered = height(vcx);
    assert!(lowered < dragged - 20.0, "{dragged} -> {lowered}");
    vcx.simulate_keystrokes("up");
    settle(vcx);
    assert!((height(vcx) - dragged).abs() <= 1.0);
    press_enter(vcx);
    assert!(vcx.debug_bounds("overview-panel").is_none());
    vcx.simulate_keystrokes("ctrl-alt-o");
    settle(vcx);
    assert!(vcx.debug_bounds("overview-panel").is_some());
}

#[gpui::test]
fn overview_shows_the_usage_of_the_providers_in_use(cx: &mut TestAppContext) {
    use sage_db::provider_usage::{HarnessQuotaSummary, ProviderUsageSummary, QuotaWindowSummary};
    use sage_domain::harness::HarnessBrand;

    let bench = open_workbench(cx, 1280.0);
    let (state, vcx) = (&bench.state, &mut *bench.vcx);
    let branded = |id: &str, brand| HarnessDefinition {
        brand: Some(brand),
        ..harness(id)
    };
    state.update(vcx, |s, cx| {
        s.sidebar_collapsed = false;
        s.harnesses = vec![
            branded("claude", HarnessBrand::Claude),
            branded("codex", HarnessBrand::Codex),
        ];
        s.selected_harness_id = Some("claude".into());
        s.provider_usage = Some(ProviderUsageSummary {
            quotas: vec![HarnessQuotaSummary {
                harness_id: "claude".into(),
                plan: None,
                limit_reached: false,
                remaining_credits: None,
                updated_at_ms: 0,
                windows: vec![QuotaWindowSummary {
                    label: None,
                    window_minutes: 300,
                    used_percent: 38.0,
                    resets_at_ms: None,
                    updated_at_ms: 0,
                }],
            }],
            providers: Vec::new(),
            updated_at_ms: 0,
        });
        cx.notify();
    });
    settle(vcx);
    assert!(vcx.debug_bounds("overview-usage-Codex").is_none());
    click(vcx, "overview-usage-Claude");
    let card = vcx.debug_bounds("surface-pop-usage-Claude").expect("card");
    let panel = vcx.debug_bounds("overview-panel").unwrap();
    assert!(card.left() >= panel.right() && card.bottom() <= panel.bottom());
    vcx.simulate_resize(size(px(640.0), px(760.0)));
    settle(vcx);
    let card = vcx.debug_bounds("surface-pop-usage-Claude").expect("card");
    assert!(card.right() <= px(640.0));
    vcx.simulate_keystrokes("escape");
    settle(vcx);
    assert!(vcx.debug_bounds("surface-pop-usage-Claude").is_none());

    let card = "surface-pop-usage-Claude";
    click(vcx, "overview-heading");
    click(vcx, "overview-heading");
    tab(vcx, CHANGES_FILES_AND_TERMINAL + 1);
    press_enter(vcx);
    let refresh_and_close = 2;
    tab(vcx, refresh_and_close);
    assert!(is_shown(vcx, card));
    press_enter(vcx);
    assert!(!is_shown(vcx, card));
    press_enter(vcx);
    assert!(is_shown(vcx, card), "the ring has the keyboard again");
    vcx.simulate_keystrokes("escape");
    settle(vcx);
    assert!(!is_shown(vcx, card));

    state.update(vcx, |s, _| s.agent_overview_percent = 20.0);
    vcx.simulate_resize(size(px(1280.0), px(480.0)));
    settle(vcx);
    let panel = vcx.debug_bounds("overview-panel").unwrap();
    let usage = vcx.debug_bounds("overview-usage").unwrap();
    assert!(usage.bottom() <= panel.bottom());
    assert!(usage.top() - panel.top() >= px(90.0));
}

#[gpui::test]
fn overview_knows_the_subagents_of_the_threads_other_chats(cx: &mut TestAppContext) {
    let bench = open_workbench(cx, 1280.0);
    let (rt, state, vcx) = (&bench.rt, &bench.state, &mut *bench.vcx);
    let (project_id, chat) = (&bench.project_id, &bench.chat);
    rt.rename_chat(project_id, chat, "Exports").unwrap();
    let side = rt.create_side_thread(project_id, chat).unwrap();
    let helper = rt.create_chat(project_id).unwrap();
    rt.engine()
        .database()
        .write_connection()
        .unwrap()
        .execute(
            "INSERT INTO delegated_subthreads(child_chat_id,project_id,parent_chat_id,
               root_chat_id,depth,lifecycle,created_at,updated_at)
             VALUES(?1,?2,?3,?3,1,'running',1,1)",
            [&helper, project_id, &side],
        )
        .unwrap();
    state.update(vcx, |s, cx| {
        s.show_overview(cx);
        let event = BackendEvent::ProjectionChanged {
            project_id: project_id.clone(),
            chat_id: chat.clone(),
        };
        s.handle_backend_event(event, cx);
    });
    for _ in 0..3 {
        settle(vcx);
        vcx.executor().advance_clock(Duration::from_secs(1));
    }
    settle(vcx);
    let known = state.read_with(vcx, |s, _| s.delegated_subthreads_for(&side).len());
    assert_eq!(known, 1);
}

#[gpui::test]
fn overview_lists_the_saved_artifacts_after_a_restart(cx: &mut TestAppContext) {
    let bench = open_workbench(cx, 1280.0);
    let chat = (bench.project_id.as_str(), bench.chat.as_str());
    save_artifact(&bench.rt, chat, "note", ArtifactKind::Markdown, 1);
    let other_chat = bench.rt.create_chat(&bench.project_id).unwrap();
    bench
        .rt
        .persist_active_chat_id(&bench.project_id, &bench.chat);
    add_session(&bench);
    let diagram = r#"{"kind":"text","payload":{"role":"assistant","text":"```mermaid\nflowchart TD\nA --> B\n```"}}"#;
    add_items(&bench, 1, "text", diagram, 1);
    for turn in 2..=150 {
        add_turn(&bench, turn, "a.rs", 1);
    }
    let state = bench.vcx.new(|cx| {
        let mut state = WorkbenchState::new(bench.rt.clone());
        state.set_window_mode(WorkbenchWindowMode::Agent, cx);
        state.open_right_pane_lens(RightPaneLens::Changes, cx);
        state.show_overview(cx);
        state
    });
    let shown = state.clone();
    let (_host, vcx) = bench
        .vcx
        .add_window_view(move |w, cx| Host(cx.new(|cx| WorkbenchView::new(shown, w, cx))));
    vcx.simulate_resize(size(px(1280.0), px(760.0)));
    settle(vcx);
    state.update(vcx, |s, cx| s.handle_backend_events(Vec::new(), cx));
    settle(vcx);
    state.read_with(vcx, |s, _| {
        assert_eq!(s.active_chat_id.as_ref(), Some(&bench.chat));
    });
    assert!(is_shown(vcx, "ov-art-0"));
    assert!(is_shown(vcx, "ov-art-1"), "the oldest turn's diagram");
    for next in [&other_chat, &bench.chat] {
        state.update(vcx, |s, cx| s.select_chat(next.clone(), cx));
        settle(vcx);
    }
    assert!(is_shown(vcx, "ov-art-1"), "after visiting another chat");
}

#[gpui::test]
fn overview_keeps_the_artifacts_of_turns_that_leave_the_page(cx: &mut TestAppContext) {
    let mut bench = open_workbench(cx, 1280.0);
    add_session(&bench);
    let diagram = r#"{"kind":"text","payload":{"role":"assistant","text":"```mermaid\nflowchart TD\nA --> B\n```"}}"#;
    add_turn(&bench, 1, "a.rs", 1);
    add_items(&bench, 2, "text", diagram, 1);
    let listed_after = |bench: &mut Bench<'_>, turn: usize| {
        add_turn(bench, turn, "a.rs", 1);
        bench.state.update(bench.vcx, |s, cx| {
            s.reload_chat_page(&bench.project_id, &bench.chat, cx);
        });
        settle(bench.vcx);
        is_shown(bench.vcx, "ov-art-0")
    };
    bench.state.update(bench.vcx, |s, cx| {
        s.open_right_pane_lens(RightPaneLens::Changes, cx);
        s.show_overview(cx);
    });
    for turn in 3..=45 {
        assert!(listed_after(&mut bench, turn), "after turn {turn}");
    }
    for turn in 46..=70 {
        add_turn(&bench, turn, "a.rs", 1);
    }
    assert!(listed_after(&mut bench, 71), "after many turns at once");

    run_sql(
        &bench,
        "INSERT INTO session_facts(project_id,chat_id,session_id,turn_id,sequence,kind,
           payload_json,payload_bytes,payload_digest,projection_revision,created_at)
         SELECT project_id,chat_id,session_id,id,ordinal,'turnUndone','{}',2,
           printf('%064d',0),1,1 FROM turns WHERE ordinal>1;",
    );
    bench.state.update(bench.vcx, |s, cx| {
        s.reload_chat_page(&bench.project_id, &bench.chat, cx);
    });
    settle(bench.vcx);
    assert!(!is_shown(bench.vcx, "ov-art-0"), "after its turn is undone");
}

#[gpui::test]
fn the_keyboard_reaches_an_artifact_in_overview_and_opens_it(cx: &mut TestAppContext) {
    let bench = open_workbench(cx, 1280.0);
    let vcx = &mut *bench.vcx;
    let chat = (bench.project_id.as_str(), bench.chat.as_str());
    for (id, kind, now_ms) in [
        ("note-1", ArtifactKind::Markdown, 1),
        ("note-2", ArtifactKind::Markdown, 2),
        ("note-3", ArtifactKind::Markdown, 3),
        ("note-4", ArtifactKind::Markdown, 4),
        ("page", ArtifactKind::Html, 1_000),
        ("spec", ArtifactKind::Markdown, 2_000),
    ] {
        save_artifact(&bench.rt, chat, id, kind, now_ms);
    }
    let event = BackendEvent::ArtifactsChanged {
        project_id: bench.project_id.clone(),
        chat_id: bench.chat.clone(),
        artifact_id: None,
    };
    bench
        .state
        .update(vcx, |s, cx| s.handle_backend_event(event, cx));
    settle(vcx);
    let live_page = "rp-art-v-page-html-live";
    assert!(!is_shown(vcx, live_page), "the newest is shown first");
    let row = bench.state.read_with(vcx, |s, _| {
        let artifacts = s.active_chat_artifact_catalog();
        artifacts.iter().position(|a| a.id == "page").unwrap()
    });
    bench.state.update(vcx, |s, cx| s.show_overview(cx));
    settle(vcx);
    bench
        .state
        .update(vcx, |s, _| s.agent_overview_percent = 20.0);
    vcx.simulate_resize(size(px(1280.0), px(480.0)));
    click(vcx, "overview-heading");
    click(vcx, "overview-heading");
    let name: &'static str = format!("ov-art-{row}").leak();
    let is_in_view = |vcx: &mut VisualTestContext| {
        let panel = vcx.debug_bounds("overview-panel").unwrap();
        vcx.debug_bounds(name).unwrap().bottom() <= panel.bottom()
    };
    assert!(!is_in_view(vcx));
    tab(vcx, CHANGES_FILES_AND_TERMINAL + row + 1);
    assert!(is_in_view(vcx));
    press_enter(vcx);
    assert!(is_shown(vcx, live_page));

    click(vcx, "overview-heading");
    click(vcx, "overview-heading");
    assert!(!is_shown(vcx, "rp-art-explorer"));
    tab(vcx, CHANGES_FILES_AND_TERMINAL + 5 + 1);
    press_enter(vcx);
    assert!(is_shown(vcx, "rp-art-explorer"));
}

#[gpui::test]
fn a_subagent_opens_beside_the_chat_or_in_its_place(cx: &mut TestAppContext) {
    let bench = open_workbench(cx, 1280.0);
    let vcx = &mut *bench.vcx;
    let request = SubagentTranscriptRequest {
        parent_chat_id: bench.chat.clone(),
        item_id: "item".into(),
        child_thread_id: "child".into(),
        role_label: "Worker".into(),
        identity: sage_ui_model::resolve_native_identity(None, None, None, &[]),
        ui_state: sage_ui_model::SubagentUiState::Completed,
        state_reason: None,
        stalled: false,
    };
    bench.state.update(vcx, |s, cx| {
        s.open_subagent(request.clone(), cx);
        s.open_subagent(request.clone(), cx);
    });
    settle(vcx);
    assert!(is_shown(vcx, "right-pane-subagent") && is_shown(vcx, "chat-pane-primary"));
    let tab = bench.state.read_with(vcx, |s, _| {
        assert_eq!(s.right_pane_subagents.tabs.len(), 1);
        s.right_pane_subagents.tabs[0].0
    });
    click(vcx, &format!("rp-tab-subagent-{tab}-x"));
    assert!(!is_shown(vcx, "right-pane-subagent"));

    let preferences = AgentPanelPreferences {
        overview_default_open: false,
        subagent_open_target: SubagentOpenTarget::Center,
    };
    bench.state.update(vcx, |s, cx| {
        s.set_agent_panel_prefs(preferences, cx);
        s.open_subagent(request, cx);
    });
    settle(vcx);
    assert!(is_shown(vcx, "subagent-heading"));
    click(vcx, "subagent-message-parent");
    assert!(!is_shown(vcx, "subagent-heading"));
    let restarted = vcx.new(|_| WorkbenchState::new(bench.rt.clone()));
    restarted.read_with(vcx, |s, _| {
        assert!(!s.overview_open);
        assert_eq!(s.agent_panel_prefs, preferences);
    });
}

#[gpui::test]
fn an_unfinished_plan_offers_to_go_on_only_after_its_turn(cx: &mut TestAppContext) {
    let bench = open_workbench(cx, 1280.0);
    (bench.state).update(bench.vcx, |s, cx| s.show_overview(cx));
    let entries = [
        ("Inspect", PlanEntryState::Completed),
        ("Edit", PlanEntryState::Pending),
    ]
    .map(|(label, state)| PlanEntry {
        label: SafeText::new("label", label).unwrap(),
        state,
    });
    let plan = ItemContent::Plan {
        entries: BoundedVec::new("entries", entries.into()).unwrap(),
        markdown: None,
    };
    let says = |role| ItemContent::Text {
        role,
        text: SafeText::new("text", "Go on").unwrap(),
        phase: None,
    };
    let own_turn = Some(says(TextRole::Assistant));
    let next_prompt = Some(says(TextRole::User));
    let ended = "The command ended after it printed a long summary of everything it did";
    for (state, newer, activity, is_offered) in [
        (TurnState::Running, None, None, false),
        (TurnState::Completed, None, None, true),
        (TurnState::Completed, own_turn, None, true),
        (TurnState::Completed, next_prompt, None, false),
        (
            TurnState::Completed,
            None,
            Some(("subagent", Activity::Running)),
            false,
        ),
        (
            TurnState::Completed,
            None,
            Some(("backgroundTask", Activity::Completed)),
            true,
        ),
    ] {
        let mut page = bench
            .rt
            .load_chat_page(&bench.project_id, &bench.chat)
            .unwrap();
        let newer = newer.map(|said| turn(&page, 2, TurnState::Completed, vec![(None, said)]));
        let planned = turn(&page, 1, state, vec![(None, plan.clone())]);
        let turns = newer.into_iter().chain([planned]).collect();
        page.session_surface = activity.map(|(kind, state)| SessionSurfaceView {
            activities: vec![SessionActivityView {
                key: "activity".into(),
                kind: RequiredText::new("kind", kind).unwrap(),
                label: RequiredText::new("label", ended).unwrap(),
                state,
                progress: RequiredText::new("progress", ended).ok(),
                command_line: None,
                stoppable: false,
            }],
            ..SessionSurfaceView::default()
        });
        bench.state.update(bench.vcx, |s, cx| {
            s.chat_pages.insert(bench.chat.clone(), loaded(page, turns));
            cx.notify();
        });
        settle(bench.vcx);
        assert_eq!(
            is_shown(bench.vcx, "ov-plan-proceed"),
            is_offered,
            "{state:?} {activity:?}"
        );
    }
    let status = bench.vcx.debug_bounds("ov-bg-status-0").unwrap();
    let panel = bench.vcx.debug_bounds("overview-panel").unwrap();
    assert!(status.right() <= panel.right(), "{status:?} {panel:?}");
    assert!(status.size.width < panel.size.width * 0.3, "{status:?}");
}

fn model(id: &str, is_default: bool) -> ModelOption {
    ModelOption {
        id: id.into(),
        name: format!("Model {id}"),
        description: None,
        is_default: Some(is_default),
        context_window: Some(200_000),
        effort_levels: Some(vec!["low".into(), "high".into()]),
    }
}

fn harness(id: &str) -> HarnessDefinition {
    HarnessDefinition {
        id: id.into(),
        name: "Test".into(),
        description: String::new(),
        install_state: "available".into(),
        source: "curated".into(),
        transport: HarnessTransport::Acp,
        binding_id: Some(format!("{id}-acp")),
        account_model_discovery: false,
        access_modes: Vec::new(),
        version: Some("1.0.0".into()),
        version_checking: false,
        bound_version: None,
        characterisation: None,
        unavailable_reason: None,
        sign_in: None,
        brand: None,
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

#[gpui::test]
fn choosing_an_effort_under_another_agent_switches_the_chat_to_it(cx: &mut TestAppContext) {
    let bench = open_workbench(cx, 640.0);
    let vcx = &mut *bench.vcx;
    bench.state.update(vcx, |s, cx| {
        s.harnesses = vec![harness("h-one"), harness("h-two")];
        s.selected_harness_id = Some("h-one".into());
        s.cache_harness_models("h-one".into(), vec![model("one", true)]);
        let two = ["two", "b", "c", "d"].map(|id| model(id, id == "two"));
        s.cache_harness_models("h-two".into(), two.into());
        cx.notify();
    });
    settle(vcx);
    for selector in [
        "comp-model-primary",
        "h-tab-primary-h-two",
        "m-effort-row-primary",
        "m-eff-primary-high",
    ] {
        click(vcx, selector);
    }
    bench.state.read_with(vcx, |s, _| {
        assert_eq!(s.selected_harness_id.as_deref(), Some("h-two"));
        assert_eq!(s.selected_model_id.as_deref(), Some("two"));
        assert_eq!(s.selected_effort.as_deref(), Some("high"));
    });
}

#[gpui::test]
fn closing_the_terminal_returns_the_focus_to_the_field_used_before(cx: &mut TestAppContext) {
    let bench = open_workbench(cx, 1280.0);
    let vcx = &mut *bench.vcx;
    let open_and_close_terminal = |vcx: &mut VisualTestContext| {
        vcx.simulate_keystrokes("ctrl-j");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !is_in_terminal(vcx) {
            assert!(Instant::now() < deadline);
            settle(vcx);
            std::thread::sleep(Duration::from_millis(10));
        }
        vcx.simulate_keystrokes("ctrl-j");
        settle(vcx);
        assert!(!is_in_terminal(vcx));
    };
    open_and_close_terminal(vcx);
    vcx.simulate_input("a");
    settle(vcx);
    bench.state.read_with(vcx, |s, _| {
        assert_eq!(s.composer_drafts[&bench.chat], "a");
    });
    vcx.simulate_keystrokes("ctrl-f");
    settle(vcx);
    let find_field = vcx.update(|w, cx| w.focused(cx));
    open_and_close_terminal(vcx);
    assert_eq!(vcx.update(|w, cx| w.focused(cx)), find_field);
}

#[gpui::test]
fn a_terminal_opened_from_the_command_palette_takes_the_focus(cx: &mut TestAppContext) {
    let bench = open_workbench(cx, 1280.0);
    let vcx = &mut *bench.vcx;
    for mode in [WorkbenchWindowMode::Agent, WorkbenchWindowMode::Editor] {
        bench.state.update(vcx, |s, cx| {
            s.set_window_mode(mode, cx);
            s.overlay = Some(ActiveOverlay::CommandPalette);
            cx.notify();
        });
        settle(vcx);
        vcx.simulate_input("Toggle Terminal");
        settle(vcx);
        vcx.simulate_keystrokes("enter");
        settle(vcx);
        assert!(is_in_terminal(vcx), "{mode:?}");
    }
}

#[gpui::test]
fn closing_a_notice_does_not_close_the_dialog_under_it(cx: &mut TestAppContext) {
    let bench = open_workbench(cx, 1280.0);
    let vcx = &mut *bench.vcx;
    let notice = bench.state.update(vcx, |s, cx| {
        s.overlay = Some(ActiveOverlay::QuickOpen);
        s.push_toast("Saved", false);
        s.undo_archive = Some(ArchivedUndo {
            host_id: sage_host_protocol::id::HostId::Local,
            project_id: bench.project_id.clone(),
            chat_id: bench.chat.clone(),
            title: "Archived chat".into(),
        });
        cx.notify();
        s.toasts.last().unwrap().id
    });
    settle(vcx);
    for selector in [
        format!("toast-card-{notice}"),
        format!("toast-dismiss-{notice}"),
        "toast-undo-archive-dismiss".into(),
    ] {
        click(vcx, &selector);
        let overlay = bench.state.read_with(vcx, |s, _| s.overlay);
        assert_eq!(overlay, Some(ActiveOverlay::QuickOpen), "{selector}");
    }
    bench.state.read_with(vcx, |s, _| {
        assert!(s.toasts.is_empty() && s.undo_archive.is_none());
    });
}

#[gpui::test]
fn the_archived_notice_goes_away_after_its_full_time(cx: &mut TestAppContext) {
    const SHOWN_FOR: Duration = Duration::from_secs(10);
    const MOMENT: Duration = Duration::from_millis(200);
    let bench = open_workbench(cx, 720.0);
    let vcx = &mut *bench.vcx;
    let archive = |vcx: &mut VisualTestContext, chat: &str| {
        bench.state.update(vcx, |s, cx| {
            s.undo_archive = Some(ArchivedUndo {
                host_id: sage_host_protocol::id::HostId::Local,
                project_id: bench.project_id.clone(),
                chat_id: chat.into(),
                title: chat.into(),
            });
            cx.notify();
        });
        settle(vcx);
    };
    let wait = |vcx: &mut VisualTestContext, time| {
        vcx.executor().advance_clock(time);
        settle(vcx);
        bench.state.read_with(vcx, |s, _| s.undo_archive.is_some())
    };
    archive(vcx, "first");
    assert!(wait(vcx, SHOWN_FOR - MOMENT));
    archive(vcx, "second");
    assert!(wait(vcx, SHOWN_FOR - MOMENT), "its own full time");

    let notice = vcx.debug_bounds("toast-undo-archive").unwrap().center();
    vcx.simulate_mouse_move(notice, None, Modifiers::none());
    assert!(wait(vcx, SHOWN_FOR * 3), "the pointer is on it");
    vcx.simulate_mouse_move(gpui::point(px(5.0), px(5.0)), None, Modifiers::none());
    assert!(wait(vcx, SHOWN_FOR - MOMENT));
    assert!(!wait(vcx, MOMENT));
    assert!(vcx.debug_bounds("toast-undo-archive").is_none());
}

#[gpui::test]
fn slow_and_failed_chats_say_so_and_a_refresh_keeps_the_text(cx: &mut TestAppContext) {
    let bench = open_workbench(cx, 1280.0);
    let vcx = &mut *bench.vcx;
    bench.state.update(vcx, |s, cx| {
        s.last_send_errors
            .insert(bench.chat.clone(), "Send failed".into());
        cx.notify();
    });
    settle(vcx);
    assert!(is_shown(vcx, "send-error-banner-primary"));

    let slow = bench.rt.create_chat(&bench.project_id).unwrap();
    bench
        .rt
        .set_chat_page_load_delay(Some(Duration::from_secs(10)));
    bench
        .state
        .update(vcx, |s, cx| s.select_chat(slow.clone(), cx));
    settle(vcx);
    for (wait, has_skeleton, has_retry) in [
        (Duration::ZERO, false, false),
        (Duration::from_millis(310), true, false),
        (Duration::from_secs(8), true, true),
        (Duration::from_secs(3), false, false),
    ] {
        advance(vcx, wait);
        let shown = ["chat-loading-skeleton", "chat-loading-skeleton-retry"]
            .map(|selector| is_shown(vcx, selector));
        assert_eq!(shown, [has_skeleton, has_retry], "after {wait:?} more");
    }
    let is_loaded = |vcx: &mut VisualTestContext| {
        bench
            .state
            .read_with(vcx, |s, _| s.chat_pages.contains_key(&slow))
    };
    assert!(is_loaded(vcx));
    bench.state.update(vcx, |s, cx| {
        s.reload_chat_page(&bench.project_id, &slow, cx);
    });
    advance(vcx, Duration::from_millis(400));
    assert!(is_loaded(vcx) && !is_shown(vcx, "chat-loading-skeleton"));

    bench.rt.set_chat_page_load_delay(None);
    advance(vcx, Duration::from_secs(10));
    bench.state.update(vcx, |s, cx| {
        s.active_chat_id = Some("missing".into());
        s.reload_chat_page(&bench.project_id, "missing", cx);
        cx.notify();
    });
    settle(vcx);
    assert!(is_shown(vcx, "chat-load-error"));
    assert!(!is_shown(vcx, "chat-loading-skeleton"));
}

#[gpui::test]
fn a_chat_opens_while_news_about_it_keeps_coming(cx: &mut TestAppContext) {
    let bench = open_workbench(cx, 1280.0);
    let vcx = &mut *bench.vcx;
    let chat = bench.rt.create_chat(&bench.project_id).unwrap();
    bench
        .rt
        .set_chat_page_load_delay(Some(Duration::from_secs(1)));
    bench
        .state
        .update(vcx, |s, cx| s.select_chat(chat.clone(), cx));
    for _ in 0..4 {
        advance(vcx, Duration::from_millis(400));
        let event = BackendEvent::ProjectionChanged {
            project_id: bench.project_id.clone(),
            chat_id: chat.clone(),
        };
        bench
            .state
            .update(vcx, |s, cx| s.handle_backend_event(event, cx));
    }
    let is_loaded = bench
        .state
        .read_with(vcx, |s, _| s.chat_pages.contains_key(&chat));
    assert!(is_loaded);
}

fn run_sql(bench: &Bench<'_>, sql: &str) {
    let connection = bench.rt.engine().database().write_connection().unwrap();
    connection.execute_batch(sql).unwrap();
}

fn add_session(bench: &Bench<'_>) {
    let capabilities = r#"{"schemaVersion":1,"protocolVersion":"1","newSession":true,"resumeSession":true,"loadSession":false,"closeSession":false,"prompt":true,"cancel":true,"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":0,"configCount":0}"#;
    run_sql(
        bench,
        &format!(
            "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
               capabilities_json,state,residency,created_at,updated_at)
             VALUES('s','{0}','{1}',0,'sage-simulator',printf('%064d',0),'{capabilities}','ready','cold',1,1);
             INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,
               artifact_digest,started_at)
             VALUES('{0}','{1}','s',1,'running',printf('%064d',0),1);",
            bench.project_id, bench.chat
        ),
    );
}

fn add_turn(bench: &Bench<'_>, turn: usize, file: &str, edits: usize) {
    let layout = bench.rt.bootstrap().unwrap().project.unwrap();
    let root = &layout.roots[0].id;
    let edit = format!(
        r#"{{"kind":"fileChangeDiff","payload":{{"resource":{{"kind":"resource","resource":{{"rootId":"{root}","relativePath":"{file}"}}}},"summary":"Updated","additions":1,"deletions":0,"operation":"updated","truncated":false}}}}"#
    );
    add_items(bench, turn, "fileChangeDiff", &edit, edits);
}

fn add_items(bench: &Bench<'_>, turn: usize, kind: &str, payload: &str, count: usize) {
    let (project, chat) = (&bench.project_id, &bench.chat);
    let digest = sage_acp_store::hex_digest(payload.as_bytes());
    run_sql(
        bench,
        &format!(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
               client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
             VALUES('t-{turn}','{project}','{chat}','s',1,{turn},'t-{turn}','completed',
               'correlated',{turn},{turn},{turn});
             WITH RECURSIVE items_of(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM items_of WHERE n<{count})
             INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
               origin,kind,lifecycle,payload_json,payload_bytes,payload_digest,created_at,
               updated_at,terminal_at)
             SELECT 'i-{turn}-'||n,'{project}','{chat}','s','t-{turn}',1,{turn}*1000+n,'primary',
               '{kind}','completed','{payload}',{},'{digest}',1,1,1 FROM items_of;",
            payload.len()
        ),
    );
}

#[gpui::test]
fn this_chat_counts_the_edits_of_turns_that_are_not_loaded(cx: &mut TestAppContext) {
    let mut bench = open_workbench(cx, 1280.0);
    add_session(&bench);
    let long_turn = 10;
    for turn in 1..=25 {
        let edits = if turn == long_turn { 300 } else { 1 };
        add_turn(&bench, turn, &format!("{turn}.rs"), edits);
    }
    let counted = |bench: &mut Bench<'_>, chat: &str| {
        bench.state.update(bench.vcx, |s, cx| {
            s.select_chat(chat.to_owned(), cx);
            s.reload_chat_page(&bench.project_id, chat, cx);
        });
        settle(bench.vcx);
        bench.state.read_with(bench.vcx, |s, _| {
            let files = s.active_chat_edited_files(false);
            let lines: u64 = files.iter().filter_map(|file| file.additions).sum();
            (files.len(), lines)
        })
    };
    let chat = bench.chat.clone();
    let fork = bench.rt.create_chat(&bench.project_id).unwrap();
    assert_eq!(counted(&mut bench, &chat), (25, 324));

    add_turn(&bench, 26, "1.rs", 1);
    assert_eq!(counted(&mut bench, &chat), (25, 325));

    run_sql(
        &bench,
        &format!(
            "INSERT INTO chat_lineage VALUES('{0}','{fork}','{0}','{chat}','s','t-25',
               'nativeFork',NULL,1);",
            bench.project_id
        ),
    );
    assert_eq!(counted(&mut bench, &fork), (25, 324), "a fork of turn 25");
}

#[gpui::test]
fn overview_counts_the_subagents_of_turns_that_are_not_loaded(cx: &mut TestAppContext) {
    let bench = open_workbench(cx, 1280.0);
    add_session(&bench);
    for (turn, name, operation) in [(1, "first", "started"), (2, "second", "completed")] {
        let agent = format!(
            r#"{{"kind":"collaboration","payload":{{"label":"{name}","message":null,"receiverLabels":[],"operation":"{operation}","agentKey":"{name}"}}}}"#
        );
        add_items(&bench, turn, "collaboration", &agent, 1);
    }
    run_sql(
        &bench,
        "INSERT INTO acp_child_thread_owners(native_child_thread_id,project_id,chat_id,session_id,
           runtime_epoch,parent_thread_id,source,created_at)
         SELECT 'first',project_id,chat_id,'s',1,'parent','codexSubAgentActivity',1 FROM items WHERE id='i-1-1';
         INSERT INTO acp_child_thread_bindings(native_child_thread_id,project_id,chat_id,session_id,
           turn_id,runtime_epoch,item_id,created_at)
         SELECT 'first',project_id,chat_id,'s',turn_id,1,id,1 FROM items WHERE id='i-1-1';
         INSERT INTO acp_child_thread_states(native_child_thread_id,project_id,chat_id,session_id,
           runtime_epoch,turn_id,turn_ordinal,state,spawn_ended,ended_at,ended_turns)
         SELECT 'first',project_id,chat_id,'s',1,'child',0,'completed',1,2,'[]' FROM items
         WHERE id='i-1-1';",
    );
    let mut last_turn = 2;
    for (newest_turn, case) in [(20, "all loaded"), (21, "one left"), (45, "read again")] {
        for turn in last_turn + 1..=newest_turn {
            add_turn(&bench, turn, "a.rs", 1);
        }
        last_turn = newest_turn;
        bench.state.update(bench.vcx, |s, cx| {
            s.show_overview(cx);
            s.select_chat(bench.chat.clone(), cx);
            s.reload_chat_page(&bench.project_id, &bench.chat, cx);
        });
        settle(bench.vcx);
        for row in ["ov-sub-i-1-1-Completed", "ov-sub-i-2-1-Completed"] {
            assert!(bench.vcx.debug_bounds(row).is_some(), "{case}: {row}");
        }
    }

    let sub_chat = bench.rt.create_chat(&bench.project_id).unwrap();
    let (project, chat) = (&bench.project_id, &sub_chat);
    let capabilities = r#"{"schemaVersion":1,"protocolVersion":"1","newSession":true,"resumeSession":true,"loadSession":false,"closeSession":false,"prompt":true,"cancel":true,"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":0,"configCount":0}"#;
    let agent = r#"{"kind":"collaboration","payload":{"label":"late","message":null,"receiverLabels":[],"operation":"started","agentKey":"late"}}"#;
    let agent_digest = sage_acp_store::hex_digest(agent.as_bytes());
    let root = bench.rt.bootstrap().unwrap().project.unwrap().roots[0]
        .id
        .clone();
    let edit = format!(
        r#"{{"kind":"fileChangeDiff","payload":{{"resource":{{"kind":"resource","resource":{{"rootId":"{root}","relativePath":"b.rs"}}}},"summary":"Updated","additions":1,"deletions":0,"operation":"updated","truncated":false}}}}"#
    );
    let edit_digest = sage_acp_store::hex_digest(edit.as_bytes());
    run_sql(
        &bench,
        &format!(
            "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
               capabilities_json,state,residency,created_at,updated_at)
             VALUES('s-late','{project}','{chat}',0,'sage-simulator',printf('%064d',0),'{capabilities}','ready','cold',1,1);
             INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,
               artifact_digest,started_at)
             VALUES('{project}','{chat}','s-late',1,'running',printf('%064d',0),1);
             INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
               client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
             VALUES('t-late-1','{project}','{chat}','s-late',1,1,'t-late-1','completed',
               'correlated',1,1,1);
             INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
               origin,kind,lifecycle,payload_json,payload_bytes,payload_digest,created_at,
               updated_at,terminal_at)
             VALUES('i-late-1','{project}','{chat}','s-late','t-late-1',1,1,'primary',
               'collaboration','completed','{agent}',{},'{agent_digest}',1,1,1);
             WITH RECURSIVE items_of(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM items_of WHERE n<300)
             INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
               origin,kind,lifecycle,payload_json,payload_bytes,payload_digest,created_at,
               updated_at,terminal_at)
             SELECT 'i-late-e-'||n,'{project}','{chat}','s-late','t-late-1',1,1+n,'primary',
               'fileChangeDiff','completed','{edit}',{},'{edit_digest}',1,1,1 FROM items_of;
             INSERT INTO acp_child_thread_owners(native_child_thread_id,project_id,chat_id,session_id,
               runtime_epoch,parent_thread_id,source,created_at)
             VALUES('late','{project}','{chat}','s-late',1,'parent','codexSubAgentActivity',1);
             INSERT INTO acp_child_thread_bindings(native_child_thread_id,project_id,chat_id,session_id,
               turn_id,runtime_epoch,item_id,created_at)
             VALUES('late','{project}','{chat}','s-late','t-late-1',1,'i-late-1',1);
             INSERT INTO acp_child_thread_states(native_child_thread_id,project_id,chat_id,session_id,
               runtime_epoch,turn_id,turn_ordinal,state,spawn_ended,ended_at,ended_turns)
             VALUES('late','{project}','{chat}','s-late',1,'child-1',0,'running',1,NULL,'[]');",
            agent.len(),
            edit.len(),
        ),
    );
    let reload_sub = |vcx: &mut VisualTestContext| {
        bench.state.update(vcx, |s, cx| {
            s.show_overview(cx);
            s.select_chat(sub_chat.clone(), cx);
            s.reload_chat_page(&bench.project_id, &sub_chat, cx);
        });
        settle(vcx);
    };
    reload_sub(bench.vcx);
    assert!(bench.vcx.debug_bounds("ov-sub-i-late-1-Running").is_some());

    run_sql(
        &bench,
        "UPDATE acp_child_thread_states
            SET state='completed',ended_at=2,ended_turns='[\"child-1\"]'
          WHERE native_child_thread_id='late';",
    );
    reload_sub(bench.vcx);
    assert!(
        bench
            .vcx
            .debug_bounds("ov-sub-i-late-1-Completed")
            .is_some(),
        "finished off-page subagent must move to Completed"
    );

    run_sql(
        &bench,
        "UPDATE acp_child_thread_states
            SET turn_id='child-2',turn_ordinal=1,state='running',ended_at=NULL
          WHERE native_child_thread_id='late';",
    );
    reload_sub(bench.vcx);
    assert!(
        bench.vcx.debug_bounds("ov-sub-i-late-1-Running").is_some(),
        "restarted off-page subagent must move back to Running"
    );
}

#[gpui::test]
fn identical_reload_notifies_after_error_or_reconciled_pending_send(cx: &mut TestAppContext) {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let bench = open_workbench(cx, 1280.0);
    add_session(&bench);
    add_turn(&bench, 1, "a.rs", 1);
    bench.state.update(bench.vcx, |s, cx| {
        s.reload_chat_page(&bench.project_id, &bench.chat, cx);
    });
    settle(bench.vcx);

    let notifications = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&notifications);
    let _observer = bench.vcx.update(|_, cx| {
        cx.observe(&bench.state, move |_, _| {
            counter.fetch_add(1, Ordering::Relaxed);
        })
    });

    notifications.store(0, Ordering::Relaxed);
    bench.state.update(bench.vcx, |s, cx| {
        s.chat_load_errors
            .insert(bench.chat.clone(), "Could not load chat".into());
        s.reload_chat_page(&bench.project_id, &bench.chat, cx);
    });
    settle(bench.vcx);
    bench.state.read_with(bench.vcx, |s, _| {
        assert!(!s.chat_load_errors.contains_key(&bench.chat));
    });
    assert!(
        notifications.load(Ordering::Relaxed) > 0,
        "clearing a load error on an identical reload must notify observers"
    );

    let page = bench
        .rt
        .load_chat_page(&bench.project_id, &bench.chat)
        .unwrap();
    notifications.store(0, Ordering::Relaxed);
    bench.state.update(bench.vcx, |s, cx| {
        s.pending_send_turns.insert(
            bench.chat.clone(),
            sage_gpui_core::state::PendingSendTurn {
                prompt_text: "hello".into(),
                display_text: "hello".into(),
                images: Vec::new(),
                started_at: Instant::now(),
                created_at_ms: 0,
                client_intent_id: "intent-1".into(),
                sending: true,
                baseline_turn_count: 0,
                baseline_latest_turn_id: None,
            },
        );
        s.apply_chat_page_update(&bench.project_id, &bench.chat, page, true, cx);
    });
    settle(bench.vcx);
    bench.state.read_with(bench.vcx, |s, _| {
        assert!(!s.pending_send_turns.contains_key(&bench.chat));
    });
    assert!(
        notifications.load(Ordering::Relaxed) > 0,
        "reconciling a waiting message on an identical reload must notify observers"
    );
}

#[gpui::test]
fn only_a_turn_with_more_than_32_files_says_that_some_are_missing(cx: &mut TestAppContext) {
    let bench = open_workbench(cx, 1280.0);
    add_session(&bench);
    add_turn(&bench, 1, "long.rs", 1);
    let page = bench.rt.load_chat_page(&bench.project_id, &bench.chat);
    let mut items = page.unwrap().turns.as_slice()[0].items.as_slice().to_vec();
    let ItemContent::FileChangeDiff { truncated, .. } = &mut items[0].content else {
        panic!("an edit was added");
    };
    *truncated = true;
    let (files, has_more) = collect_turn_file_changes(&items);
    assert_eq!((files.len(), has_more), (1, false));

    let first = items[0].clone();
    items.extend((0..32).map(|file| {
        let mut item = first.clone();
        let ItemContent::FileChangeDiff { changes, .. } = &mut item.content else {
            panic!("an edit was added");
        };
        let mut change = changes.as_slice()[0].clone();
        let SafeResourceLocation::Resource { resource } = &mut change.resource else {
            panic!("the file is in the project");
        };
        resource.relative_path = SafeText::new("path", format!("{file}.rs")).unwrap();
        *changes = BoundedVec::new("changes", vec![change]).unwrap();
        item
    }));
    let (files, has_more) = collect_turn_file_changes(&items);
    assert_eq!((files.len(), has_more), (32, true));
}

#[gpui::test]
fn overview_names_the_folder_of_each_branch(cx: &mut TestAppContext) {
    let bench = open_workbench(cx, 1280.0);
    bench.state.update(bench.vcx, |s, cx| {
        s.show_overview(cx);
        let project = s.active_project.as_mut().unwrap();
        let mut second = project.roots[0].clone();
        second.id = "second".into();
        second.name = "docs".into();
        project.roots.push(second);
        s.repositories.roots = [&project.roots[0].id, "second"]
            .map(|root| {
                let mut status = RootRepositoryStatus::not_repository(root, 0);
                status.state = "repository".into();
                status.branch = Some("main".into());
                status
            })
            .into();
        cx.notify();
    });
    bench.vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(bench.vcx.debug_bounds("ov-git-folder-docs").is_some());
}

#[gpui::test]
fn overview_git_resubscribes_across_modes_isolates_child_repos_and_clears_remote(
    cx: &mut TestAppContext,
) {
    let bench = open_workbench(cx, 1280.0);
    let pid = bench.project_id.clone();

    bench.state.update(bench.vcx, |s, cx| {
        s.set_window_mode(WorkbenchWindowMode::Surface, cx);
    });
    assert_eq!(bench.rt.repo_state().subscribed_branch_project(), None);
    bench.state.update(bench.vcx, |s, cx| {
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
    });
    assert_eq!(
        bench.rt.repo_state().subscribed_branch_project().as_deref(),
        Some(pid.as_str())
    );
    bench.state.update(bench.vcx, |s, cx| {
        s.editor_rail_tab = EditorRailTab::Explorer;
        s.set_window_mode(WorkbenchWindowMode::Editor, cx);
    });
    assert_eq!(bench.rt.repo_state().subscribed_branch_project(), None);
    bench.state.update(bench.vcx, |s, cx| {
        s.show_editor_side_bar(EditorRailTab::PullRequest, cx);
    });
    assert_eq!(
        bench.rt.repo_state().subscribed_branch_project().as_deref(),
        Some(pid.as_str())
    );

    bench.state.update(bench.vcx, |s, cx| {
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.show_overview(cx);
        let root_id = s.active_project.as_ref().unwrap().roots[0].id.clone();
        s.repositories.roots = vec![RootRepositoryStatus::not_repository(&root_id, 0)];
        let mut child = RootRepositoryStatus::not_repository(format!("{root_id}/svc"), 0);
        child.state = sage_git::CHILD_REPOSITORY_STATE.into();
        child.branch = Some("feat/api-v2".into());
        s.repositories.child_repos = vec![child];
        cx.notify();
    });
    settle(bench.vcx);
    assert!(is_shown(bench.vcx, "ov-git-branch-0"));
    assert!(is_shown(bench.vcx, "ov-git-folder-svc"));
    assert!(!is_shown(bench.vcx, "ov-git-open-editor"));
    assert!(!is_shown(bench.vcx, "comp-foot-branch-primary"));

    bench.state.update(bench.vcx, |s, cx| {
        s.hosts.active_host_id =
            sage_host_protocol::id::HostId::Remote(sage_host_protocol::id::HostInstanceId::new());
        s.open_project_in_agent_async("remote-other", cx);
    });
    bench.state.read_with(bench.vcx, |s, _| {
        assert!(s.repositories.roots.is_empty());
        assert!(s.repositories.child_repos.is_empty());
        assert_eq!(s.selected_pr_url(), None);
    });
}

#[gpui::test]
fn overview_view_pr_files_matches_owning_root_across_shared_branches(cx: &mut TestAppContext) {
    let git = |dir: &std::path::Path, args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    let make_repo = |dir: &std::path::Path, slug: &str, unique_file: &str| {
        std::fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("README.md"), "base\n").unwrap();
        git(dir, &["add", "."]);
        git(dir, &["commit", "-q", "-m", "init"]);
        git(
            dir,
            &[
                "remote",
                "add",
                "origin",
                &format!("https://github.com/{slug}.git"),
            ],
        );
        git(dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(dir, &["switch", "-q", "-c", "feat/shared"]);
        std::fs::write(dir.join(unique_file), "fn main() {}\n").unwrap();
        git(dir, &["add", "."]);
        git(dir, &["commit", "-q", "-m", "feat"]);
    };

    let bench = open_workbench(cx, 1280.0);
    let r1 = bench._folder.join("r1");
    let r2 = bench._folder.join("r2");
    let r3_parent = bench._folder.join("parent");
    make_repo(&r1, "octo/one", "first-only.rs");
    make_repo(&r2, "octo/two", "second-only.rs");
    make_repo(&r3_parent.join("svc"), "octo/child", "child-only.rs");

    let gh_src = bench._folder.join("fake_gh.rs");
    let gh_bin = bench._folder.join(if cfg!(windows) {
        "fake_gh.exe"
    } else {
        "fake_gh"
    });
    let gh_code = r##"
        fn main() {
            let args: Vec<String> = std::env::args().collect();
            match args.get(1).map(String::as_str) {
                Some("--version") => {
                    println!("gh version 2.70.0");
                    return;
                }
                Some("auth") => return,
                _ => {}
            }
            let repo = args.iter().find_map(|a| a.strip_prefix("r=")).unwrap_or("");
            let (num, title) = match repo {
                "one" => (11, "First repo PR"),
                "two" => (22, "Second repo PR"),
                "child" => (33, "Child repo PR"),
                _ => {
                    println!(
                        "{}",
                        r#"{"data":{"repository":{"branchPulls":{"nodes":[]}}}}"#
                    );
                    return;
                }
            };
            println!(
                r#"{{"data":{{"repository":{{"branchPulls":{{"nodes":[{{"number":{num},"url":"https://github.com/octo/{repo}/pull/{num}","title":"{title}","state":"OPEN","isDraft":false,"headRefName":"feat/shared","baseRefName":"main","updatedAt":"2026-12-29T00:00:00Z","author":{{"login":"octo"}}}}]}}}}}}}}"#
            );
        }
    "##;
    std::fs::write(&gh_src, gh_code).unwrap();
    let built = std::process::Command::new("rustc")
        .arg(&gh_src)
        .arg("-o")
        .arg(&gh_bin)
        .output()
        .expect("compile fake gh");
    assert!(
        built.status.success(),
        "rustc fake_gh failed: {}",
        String::from_utf8_lossy(&built.stderr)
    );

    bench
        .rt
        .repo_state()
        .set_gh_config(sage_repo_state::GhConfig {
            program: gh_bin,
            env_overrides: Vec::new(),
            timeout: Duration::from_secs(10),
        });
    let created = bench.rt.create_project(&r1).unwrap();
    let project = created.project.unwrap();
    let project = bench.rt.add_project_root(&project.id, &r2).unwrap();
    let project = bench.rt.add_project_root(&project.id, &r3_parent).unwrap();
    let pid = project.id.clone();
    let chat = bench.rt.create_chat(&pid).unwrap();
    let snap = bench
        .rt
        .tokio_handle()
        .block_on(
            bench
                .rt
                .repo_state()
                .refresh_and_wait(&pid, sage_repo_state::RefreshReason::ProjectActivated),
        )
        .unwrap();
    let status = snap.status.clone();
    bench.state.update(bench.vcx, |s, cx| {
        s.active_project = Some(project);
        s.repositories = status;
        s.select_chat(chat, cx);
        s.agent_overview_percent = 80.0;
        s.show_overview(cx);
        s.set_window_mode(WorkbenchWindowMode::Surface, cx);
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        cx.notify();
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    while bench
        .rt
        .branch_pull_requests(sage_host_protocol::id::HostId::Local, &pid)
        .len()
        < 3
    {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for 3 branch PRs: sub={:?} prs={:?} err={:?} forge={:?}",
            bench.rt.repo_state().subscribed_branch_project(),
            bench
                .rt
                .branch_pull_requests(sage_host_protocol::id::HostId::Local, &pid),
            bench
                .rt
                .branch_pull_requests_error(sage_host_protocol::id::HostId::Local, &pid),
            bench
                .rt
                .branch_forge(sage_host_protocol::id::HostId::Local, &pid),
        );
        settle(bench.vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    bench.state.update(bench.vcx, |_, cx| cx.notify());
    settle(bench.vcx);

    // Top-level roots (#11, #22) get View PR files; child repo (#33 on same feat/shared) does not.
    assert!(is_shown(bench.vcx, "ov-pr-0") && is_shown(bench.vcx, "ov-pr-files-0"));
    assert!(is_shown(bench.vcx, "ov-pr-1") && is_shown(bench.vcx, "ov-pr-files-1"));
    assert!(is_shown(bench.vcx, "ov-pr-2") && !is_shown(bench.vcx, "ov-pr-files-2"));

    // Click View PR files on #22 (second root on feat/shared): must render #22 and r2's file.
    let pr1 = bench.vcx.debug_bounds("ov-pr-1").unwrap().center();
    bench
        .vcx
        .simulate_mouse_move(pr1, None, Modifiers::default());
    settle(bench.vcx);
    click(bench.vcx, "ov-pr-files-1");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !is_shown(bench.vcx, "pull-request-file-second-only.rs") {
        assert!(
            Instant::now() < deadline,
            "timed out loading PR #22 files from r2: mode={:?} rail={:?} sel={:?} h22={} h11={} details={} first={} pr_roots={:?}",
            bench.state.read_with(bench.vcx, |s, _| s.window_mode),
            bench.state.read_with(bench.vcx, |s, _| s.editor_rail_tab),
            bench
                .state
                .read_with(bench.vcx, |s, _| s.selected_pr_url().map(str::to_owned)),
            is_shown(bench.vcx, "pull-request-heading-22"),
            is_shown(bench.vcx, "pull-request-heading-11"),
            is_shown(bench.vcx, "pull-request-details"),
            is_shown(bench.vcx, "pull-request-file-first-only.rs"),
            bench
                .rt
                .branch_pull_request_roots(sage_host_protocol::id::HostId::Local, &pid),
        );
        settle(bench.vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(is_shown(bench.vcx, "pull-request-heading-22"));
    assert!(!is_shown(bench.vcx, "pull-request-heading-11"));
    assert!(!is_shown(bench.vcx, "pull-request-file-first-only.rs"));
    bench.state.read_with(bench.vcx, |s, _| {
        assert_eq!(s.window_mode, WorkbenchWindowMode::Editor);
        assert_eq!(s.editor_rail_tab, EditorRailTab::PullRequest);
        assert!(s.editor_origin.is_some());
    });

    // Switch back to Agent and click View PR files on #11 (first root on feat/shared).
    bench.state.update(bench.vcx, |s, cx| {
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
    });
    settle(bench.vcx);
    let pr0 = bench.vcx.debug_bounds("ov-pr-0").unwrap().center();
    bench
        .vcx
        .simulate_mouse_move(pr0, None, Modifiers::default());
    settle(bench.vcx);
    click(bench.vcx, "ov-pr-files-0");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !is_shown(bench.vcx, "pull-request-file-first-only.rs") {
        assert!(
            Instant::now() < deadline,
            "timed out loading PR #11 files from r1"
        );
        settle(bench.vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(is_shown(bench.vcx, "pull-request-heading-11"));
    assert!(!is_shown(bench.vcx, "pull-request-heading-22"));
    assert!(!is_shown(bench.vcx, "pull-request-file-second-only.rs"));
}

#[gpui::test]
fn overview_orders_open_prs_first_and_labels_multi_repo_rows(cx: &mut TestAppContext) {
    let git = |dir: &std::path::Path, args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .expect("run git");
        assert!(out.status.success(), "git {args:?} failed");
    };
    let make_repo = |dir: &std::path::Path, slug: &str, branch: &str, unique_file: &str| {
        std::fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("README.md"), "base\n").unwrap();
        git(dir, &["add", "."]);
        git(dir, &["commit", "-q", "-m", "init"]);
        git(
            dir,
            &[
                "remote",
                "add",
                "origin",
                &format!("https://github.com/{slug}.git"),
            ],
        );
        git(dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(dir, &["switch", "-q", "-c", branch]);
        std::fs::write(dir.join(unique_file), "fn main() {}\n").unwrap();
        git(dir, &["add", "."]);
        git(dir, &["commit", "-q", "-m", "feat"]);
    };

    let bench = open_workbench(cx, 1280.0);
    let r1 = bench._folder.join("r1");
    let r2 = bench._folder.join("r2");
    make_repo(&r1, "octo/alpha", "feat/a", "alpha-only.rs");
    make_repo(&r2, "Octo/beta", "feat/b", "beta-only.rs");

    let gh_src = bench._folder.join("fake_gh_order.rs");
    let gh_bin = bench._folder.join(if cfg!(windows) {
        "fake_gh_order.exe"
    } else {
        "fake_gh_order"
    });
    let gh_code = r##"
        fn main() {
            let args: Vec<String> = std::env::args().collect();
            match args.get(1).map(String::as_str) {
                Some("--version") => { println!("gh version 2.70.0"); return; }
                Some("auth") => return,
                _ => {}
            }
            let repo = args.iter().find_map(|a| a.strip_prefix("r=")).unwrap_or("");
            match repo {
                "alpha" => println!(
                    r#"{{"data":{{"repository":{{"branchPulls":{{"totalCount":18,"nodes":[
                        {{"number":1,"url":"https://github.com/octo/alpha/pull/1","title":"Merged one","state":"MERGED","isDraft":false,"headRefName":"feat/a","baseRefName":"main","updatedAt":"2026-12-29T00:00:00Z","author":{{"login":"octo"}}}},
                        {{"number":2,"url":"https://github.com/octo/alpha/pull/2","title":"Merged two","state":"MERGED","isDraft":false,"headRefName":"feat/a","baseRefName":"main","updatedAt":"2026-12-29T00:00:00Z","author":{{"login":"octo"}}}},
                        {{"number":3,"url":"https://github.com/octo/alpha/pull/3","title":"Merged three","state":"MERGED","isDraft":false,"headRefName":"feat/a","baseRefName":"main","updatedAt":"2026-12-29T00:00:00Z","author":{{"login":"octo"}}}}
                    ]}}}}}}}}"#
                ),
                "beta" => println!(
                    r#"{{"data":{{"repository":{{"p1":{{"number":1,"url":"https://github.com/octo/beta/pull/1","title":"Active beta PR","state":"OPEN","isDraft":false,"headRefName":"feat/b","baseRefName":"main"}},
                    "branchPulls":{{"totalCount":1,"nodes":[
                        {{"number":1,"url":"https://github.com/octo/beta/pull/1","title":"Active beta PR","state":"OPEN","isDraft":false,"headRefName":"feat/b","baseRefName":"main","updatedAt":"2026-12-29T00:00:00Z","author":{{"login":"octo"}}}}
                    ]}}}}}}}}"#
                ),
                _ => println!(r#"{{"data":{{"repository":{{"branchPulls":{{"nodes":[]}}}}}}}}"#),
            }
        }
    "##;
    std::fs::write(&gh_src, gh_code).unwrap();
    let built = std::process::Command::new("rustc")
        .arg(&gh_src)
        .arg("-o")
        .arg(&gh_bin)
        .output()
        .expect("compile fake gh");
    assert!(built.status.success());

    bench
        .rt
        .repo_state()
        .set_gh_config(sage_repo_state::GhConfig {
            program: gh_bin,
            env_overrides: Vec::new(),
            timeout: Duration::from_secs(10),
        });
    let project = bench.rt.create_project(&r1).unwrap().project.unwrap();
    let project = bench.rt.add_project_root(&project.id, &r2).unwrap();
    let pid = project.id.clone();
    let chat = bench.rt.create_chat(&pid).unwrap();
    let repo_state = bench.rt.repo_state();
    let linked = "https://github.com/octo/beta/pull/1".to_owned();
    repo_state.link_chat_pull_requests(&chat, &[linked]);
    let linking_chat = chat.clone();
    let status = bench
        .rt
        .tokio_handle()
        .block_on(
            bench
                .rt
                .repo_state()
                .refresh_and_wait(&pid, sage_repo_state::RefreshReason::ProjectActivated),
        )
        .unwrap()
        .status
        .clone();
    bench.state.update(bench.vcx, |s, cx| {
        s.active_project = Some(project);
        s.repositories = status;
        s.select_chat(chat, cx);
        s.agent_overview_percent = 80.0;
        s.show_overview(cx);
        s.set_window_mode(WorkbenchWindowMode::Surface, cx);
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        cx.notify();
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    let host = sage_host_protocol::id::HostId::Local;
    while bench.rt.branch_pull_requests(host, &pid).len() < 4
        || bench.rt.linked_pull_requests(host)[&linking_chat][0]
            .head_ref
            .is_none()
    {
        assert!(Instant::now() < deadline, "timed out waiting for 4 PRs");
        settle(bench.vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    bench.state.update(bench.vcx, |s, cx| {
        s.chat_pull_requests = s.runtime.linked_pull_requests(host);
        cx.notify();
    });
    settle(bench.vcx);

    // Folder 2's OPEN PR #1 sorts ahead of folder 1's 3 MERGED PRs, rows carry repo labels,
    // and one row opens the 4th (merged) PR, then the 15 that Sage only counts.
    assert!(is_shown(bench.vcx, "ov-pr-repo-0-r2"));
    assert!(is_shown(bench.vcx, "ov-pr-repo-1-r1"));
    assert!(is_shown(bench.vcx, "ov-pr-repo-2-r1"));
    assert!(!is_shown(bench.vcx, "ov-pr-3") && !is_shown(bench.vcx, "ov-pr-unlisted-0"));
    click(bench.vcx, "ov-pr-more");
    assert!(is_shown(bench.vcx, "ov-pr-3"));
    click(bench.vcx, "ov-pr-more");
    assert!(!is_shown(bench.vcx, "ov-pr-3"));
    click(bench.vcx, "ov-pr-more");
    assert!(!is_shown(bench.vcx, "ov-pr-unlisted-1"));
    click(bench.vcx, "ov-pr-unlisted-0");
    let list = "https://github.com/octo/alpha/pulls?q=is%3Apr+head%3Afeat%2Fa";
    assert_eq!(bench.vcx.opened_url().as_deref(), Some(list));

    let pr0 = bench.vcx.debug_bounds("ov-pr-0").unwrap().center();
    bench
        .vcx
        .simulate_mouse_move(pr0, None, Modifiers::default());
    settle(bench.vcx);
    click(bench.vcx, "ov-pr-files-0");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !is_shown(bench.vcx, "pull-request-file-beta-only.rs") {
        assert!(
            Instant::now() < deadline,
            "row 0 must open r2's OPEN PR #1 files"
        );
        settle(bench.vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(is_shown(bench.vcx, "pull-request-heading-1"));
    assert!(!is_shown(bench.vcx, "pull-request-file-alpha-only.rs"));
}
