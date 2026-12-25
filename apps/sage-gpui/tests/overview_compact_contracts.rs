mod chat_turns;
mod project_with_chat;

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use chat_turns::{loaded, turn};
use gpui::{
    AppContext as _, Context, Entity, IntoElement, Modifiers, ParentElement as _, Render,
    ScrollDelta, ScrollEvent, Styled as _, TestAppContext, VisualTestContext, Window, div, point,
    px, size,
};
use project_with_chat::ProjectWithChat;
use sage_acp_protocol::contract::{BoundedVec, SafeText};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{ItemContent, PlanEntry, PlanEntryState};
use sage_core::artifacts::{ArtifactKind, CreateArtifactInput};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::{HarnessDefinition, HarnessTransport, ModelOption};
use sage_gpui::runtime::{BackendEvent, BackendRuntime};
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{
    ActiveOverlay, ArchivedUndo, RightPaneLens, SubagentTranscriptRequest, WorkbenchState,
};
use sage_test_support::TestTempDir;
use sage_workbench_store::{AgentPanelPreferences, SubagentOpenTarget};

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
        let _ = self.rt.terminals().shutdown();
        self.rt.shutdown_background_workers();
    }
}

fn open_workbench(cx: &mut TestAppContext, width: f32) -> Bench<'_> {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui::shell::register_keybindings(cx);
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
fn overview_stays_open_beside_the_chat_and_gives_way_when_space_is_short(cx: &mut TestAppContext) {
    let bench = open_workbench(cx, 1280.0);
    let vcx = &mut *bench.vcx;
    let panel = vcx.debug_bounds("overview-panel").unwrap();
    let pane = vcx.debug_bounds("chat-pane-primary").unwrap();
    let outside = point(pane.origin.x + px(40.0), pane.center().y);
    assert!(!panel.contains(&outside));
    vcx.simulate_click(outside, Modifiers::default());
    vcx.simulate_event(ScrollEvent {
        position: outside,
        delta: ScrollDelta::Pixels(point(px(0.0), px(-120.0))),
        ..Default::default()
    });
    settle(vcx);
    assert!(is_shown(vcx, "overview-panel"));

    bench.state.update(vcx, |s, cx| {
        s.open_right_pane_lens(RightPaneLens::Changes, cx)
    });
    settle(vcx);
    assert!(!is_shown(vcx, "overview-panel"));
    bench
        .state
        .update(vcx, |s, cx| s.set_right_pane(false, false, cx));
    settle(vcx);
    assert!(is_shown(vcx, "overview-panel"));

    vcx.simulate_resize(size(px(640.0), px(760.0)));
    settle(vcx);
    assert!(!is_shown(vcx, "overview-panel"));
    click(vcx, "titlebar-overview");
    assert!(is_shown(vcx, "overview-panel"));
    vcx.simulate_keystrokes("escape");
    settle(vcx);
    assert!(!is_shown(vcx, "overview-panel"));

    vcx.simulate_resize(size(px(1280.0), px(760.0)));
    settle(vcx);
    click(vcx, "overview-close-btn");
    assert!(!is_shown(vcx, "overview-panel"));
}

#[gpui::test]
fn an_artifact_row_in_overview_opens_that_artifact(cx: &mut TestAppContext) {
    let bench = open_workbench(cx, 640.0);
    let vcx = &mut *bench.vcx;
    for (id, kind, now_ms) in [
        ("page", ArtifactKind::Html, 1_000),
        ("spec", ArtifactKind::Markdown, 2_000),
    ] {
        bench
            .rt
            .upsert_chat_artifact(&CreateArtifactInput {
                id: id.into(),
                project_id: bench.project_id.clone(),
                chat_id: bench.chat.clone(),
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
    let event = BackendEvent::ArtifactsChanged {
        project_id: bench.project_id.clone(),
        chat_id: bench.chat.clone(),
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
    click(vcx, "titlebar-overview");
    click(vcx, &format!("ov-art-{row}"));
    assert!(is_shown(vcx, live_page));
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
    for (state, is_offered) in [(TurnState::Running, false), (TurnState::Completed, true)] {
        let page = bench
            .rt
            .load_chat_page(&bench.project_id, &bench.chat)
            .unwrap();
        let turn = turn(&page, 1, state, vec![(None, plan.clone())]);
        bench.state.update(bench.vcx, |s, cx| {
            s.chat_pages
                .insert(bench.chat.clone(), loaded(page, vec![turn]));
            cx.notify();
        });
        settle(bench.vcx);
        assert_eq!(
            is_shown(bench.vcx, "ov-plan-proceed"),
            is_offered,
            "{state:?}"
        );
    }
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

fn run_sql(bench: &Bench<'_>, sql: &str) {
    let connection = bench.rt.database().write_connection().unwrap();
    connection.execute_batch(sql).unwrap();
}

fn add_turn(bench: &Bench<'_>, turn: usize, file: &str, edits: usize) {
    let (project, chat) = (&bench.project_id, &bench.chat);
    let layout = bench.rt.bootstrap().unwrap().project.unwrap();
    let root = &layout.roots[0].id;
    let edit = format!(
        r#"{{"kind":"fileChangeDiff","payload":{{"resource":{{"kind":"resource","resource":{{"rootId":"{root}","relativePath":"{file}"}}}},"summary":"Updated","additions":1,"deletions":0,"operation":"updated","truncated":false}}}}"#
    );
    let digest = sage_acp_store::hex_digest(edit.as_bytes());
    run_sql(
        bench,
        &format!(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
               client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
             VALUES('t-{turn}','{project}','{chat}','s',1,{turn},'t-{turn}','completed',
               'correlated',1,1,1);
             WITH RECURSIVE edits(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM edits WHERE n<{edits})
             INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
               origin,kind,lifecycle,payload_json,payload_bytes,payload_digest,created_at,
               updated_at,terminal_at)
             SELECT 'i-{turn}-'||n,'{project}','{chat}','s','t-{turn}',1,{turn}*1000+n,'primary',
               'fileChangeDiff','completed','{edit}',{},'{digest}',1,1,1 FROM edits;",
            edit.len()
        ),
    );
}

#[gpui::test]
fn this_chat_counts_the_edits_of_turns_that_are_not_loaded(cx: &mut TestAppContext) {
    let mut bench = open_workbench(cx, 1280.0);
    let capabilities = r#"{"schemaVersion":1,"protocolVersion":"1","newSession":true,"resumeSession":true,"loadSession":false,"closeSession":false,"prompt":true,"cancel":true,"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":0,"configCount":0}"#;
    run_sql(
        &bench,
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
        let was_counting = Rc::new(Cell::new(false));
        let seen = was_counting.clone();
        let watch = bench.vcx.update(|_, cx| {
            cx.observe(&bench.state, move |state, cx| {
                let state = state.read(cx);
                let chat = state.active_chat_id.as_deref().unwrap();
                if state.is_counting_edits(chat) {
                    seen.set(true);
                    let files = state.active_chat_edited_files(false);
                    assert!(files.iter().all(|file| file.additions.is_none()));
                }
            })
        });
        settle(bench.vcx);
        drop(watch);
        assert!(!is_shown(bench.vcx, "ov-surf-changes-status"));
        bench.state.read_with(bench.vcx, |s, _| {
            let files = s.active_chat_edited_files(false);
            let lines: u64 = files.iter().filter_map(|file| file.additions).sum();
            (files.len(), lines, was_counting.get())
        })
    };
    let chat = bench.chat.clone();
    let fork = bench.rt.create_chat(&bench.project_id).unwrap();
    assert_eq!(counted(&mut bench, &chat), (25, 324, true));

    add_turn(&bench, 26, "1.rs", 1);
    assert_eq!(counted(&mut bench, &chat), (25, 325, false));

    run_sql(
        &bench,
        &format!(
            "INSERT INTO chat_lineage VALUES('{0}','{fork}','{0}','{chat}','s','t-25',
               'nativeFork',NULL,1);",
            bench.project_id
        ),
    );
    assert_eq!(
        counted(&mut bench, &fork),
        (25, 324, true),
        "a fork of turn 25"
    );
}
