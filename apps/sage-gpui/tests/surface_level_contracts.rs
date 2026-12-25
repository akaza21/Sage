use std::time::Duration;

use gpui::{
    AppContext as _, KeyUpEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    TestAppContext, VisualTestContext, point, px, size,
};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, RuntimeEpoch, SageAgentSessionId, SageTurnId,
};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{PENDING_CAPABILITIES_JSON, TurnProjection, hex_digest};
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui::platform::label;
use sage_gpui::runtime::{BackendEvent, BackendRuntime};
use sage_gpui::shell::{WorkbenchView, display_chat_title};
use sage_gpui::state::{
    ActiveOverlay, EditorOriginChat, PendingSendSnapshot, SettingsSection,
    SubagentTranscriptRequest, SurfacePage, WorkbenchState,
};
use sage_gpui::ui::Status;
use sage_ui_model::EditorChatPopoverMode;
use sage_workbench_store::{
    EditorValue, NotificationPreference, PullRequestRecord, SavedThreadView, SideChatStore as _,
    WorkbenchStore as _,
};

struct Bench<'a> {
    rt: BackendRuntime,
    state: gpui::Entity<WorkbenchState>,
    project_id: String,
    chat_a: String,
    chat_b: String,
    vcx: &'a mut VisualTestContext,
    base: std::path::PathBuf,
}

impl Drop for Bench<'_> {
    fn drop(&mut self) {
        self.rt.shutdown_background_workers();
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

impl Bench<'_> {
    fn settle(&mut self) {
        for _ in 0..4 {
            self.vcx.update(|w, cx| w.draw(cx).clear(cx));
            self.vcx.run_until_parked();
        }
    }

    fn press(&mut self, chord: &str) {
        self.vcx.simulate_keystrokes(chord);
        self.settle();
    }

    fn press_enter(&mut self) {
        self.press("enter");
        let keystroke = Keystroke::parse("enter").unwrap();
        self.vcx.simulate_event(KeyUpEvent { keystroke });
        self.settle();
    }

    fn click(&mut self, selector: &'static str) {
        let bounds = self.vcx.debug_bounds(selector).expect(selector);
        self.vcx
            .simulate_click(bounds.center(), Modifiers::default());
        self.settle();
    }

    fn tab_and_press_enter(&mut self, tabs: usize) {
        for _ in 0..tabs {
            self.vcx.update(|w, cx| w.focus_next(cx));
        }
        self.press_enter();
    }

    fn right_click(&mut self, selector: &'static str) {
        let at = self.vcx.debug_bounds(selector).expect(selector).center();
        let (button, keys) = (MouseButton::Right, Modifiers::default());
        self.vcx.simulate_mouse_down(at, button, keys);
        self.vcx.simulate_mouse_up(at, button, keys);
        self.settle();
    }

    fn double_click(&mut self, selector: &'static str) {
        let position = self.vcx.debug_bounds(selector).expect(selector).center();
        for click_count in [1, 2] {
            self.vcx.simulate_event(MouseDownEvent {
                position,
                button: MouseButton::Left,
                click_count,
                ..Default::default()
            });
            self.vcx.simulate_event(MouseUpEvent {
                position,
                button: MouseButton::Left,
                click_count,
                ..Default::default()
            });
            self.settle();
        }
    }

    fn shows(&mut self, selector: &str) -> bool {
        let selector: &'static str = selector.to_owned().leak();
        self.vcx.debug_bounds(selector).is_some()
    }

    fn wait_for_refresh(&mut self) {
        let second = std::time::Duration::from_secs(1);
        self.vcx.executor().advance_clock(second);
        self.settle();
    }

    fn page_row_top(&mut self, key: &str) -> Option<f32> {
        let selector: &'static str = format!("surface-row-{key}").leak();
        let bounds = self.vcx.debug_bounds(selector)?;
        Some(f32::from(bounds.origin.y))
    }

    fn hover_thread(&mut self, chat_id: &str) {
        let row: &'static str = format!("thread-row-{chat_id}").leak();
        let at = self.vcx.debug_bounds(row).expect(row).center();
        self.vcx.simulate_mouse_move(at, None, Modifiers::default());
        self.settle();
    }

    fn done(&mut self) -> Vec<String> {
        let mut done: Vec<_> = self.read(|s| s.done_chat_ids.iter().cloned().collect());
        done.sort();
        done
    }

    fn click_on_thread(&mut self, chat_id: &str, action: &str) {
        self.hover_thread(chat_id);
        self.click(format!("thread-{action}-{chat_id}").leak());
    }

    fn row_top(&mut self, chat_id: &str) -> Option<f32> {
        let selector: &'static str = format!("thread-row-{chat_id}").leak();
        let bounds = self.vcx.debug_bounds(selector)?;
        Some(f32::from(bounds.origin.y))
    }

    fn is_card_in(&mut self, chat_id: &str, lane: &'static str) -> bool {
        let card: &'static str = format!("thread-card-{chat_id}").leak();
        let card = self.vcx.debug_bounds(card).expect(card);
        let lane = self.vcx.debug_bounds(lane).expect(lane);
        lane.contains(&card.center())
    }

    fn seed_chats(&mut self, project_id: &str, prefix: &str, count: i64) {
        let conn = self.rt.database().write_connection().unwrap();
        for sql in [
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<?3)
             INSERT INTO chats(id,project_id,ordinal,title,created_at,updated_at)
             SELECT ?2||'-'||i,?1,
               i+(SELECT COALESCE(MAX(ordinal),0) FROM chats WHERE project_id=?1),?2||' '||i,i,i FROM n",
            "INSERT INTO workbench_tabs(id,project_id,kind,title,position,created_at,updated_at)
             SELECT id,project_id,'chat',title,ordinal,created_at,updated_at FROM chats
             WHERE project_id=?1 AND id LIKE ?2||'-%' AND ?3>0",
            "INSERT INTO chat_tabs(project_id,chat_id,tab_id,attached_at)
             SELECT project_id,id,id,1 FROM chats
             WHERE project_id=?1 AND id LIKE ?2||'-%' AND ?3>0",
        ] {
            conn.execute(sql, (project_id, prefix, count)).unwrap();
        }
        drop(conn);
        self.chat_changed(project_id, &format!("{prefix}-1"));
    }

    fn chat_changed(&mut self, project_id: &str, chat_id: &str) {
        let event = BackendEvent::ProjectionChanged {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
        };
        self.state
            .update(self.vcx, |s, cx| s.handle_backend_event(event, cx));
        self.vcx.run_until_parked();
        self.vcx.executor().advance_clock(Duration::from_secs(1));
        self.settle();
    }

    fn open_threads(&mut self) {
        self.press(label("cmd-1", "ctrl-1"));
        self.click("surface-rail-threads");
        self.settle();
    }

    fn read<T>(&mut self, read: impl FnOnce(&WorkbenchState) -> T) -> T {
        self.state.read_with(self.vcx, |s, _| read(s))
    }

    fn listed(&mut self, chat_id: &str) -> (String, String) {
        self.wait_for_refresh();
        self.read(|s| {
            let mut rows = s.thread_list().rows().iter();
            let row = rows.find(|row| row.thread.thread_id == chat_id);
            let thread = &row.expect("listed").thread;
            let title = display_chat_title(&thread.title);
            (title, thread.project_id.clone())
        })
    }

    fn read_through(&self) -> i64 {
        let marks = self.rt.settings().chat_read_marks().unwrap().marks;
        marks
            .iter()
            .find(|mark| mark.chat_id == self.chat_a)
            .map_or(0, |mark| mark.read_through)
    }

    fn project_turn(&mut self, turn: &SageTurnId, session: &SageAgentSessionId, state: TurnState) {
        let (project_id, chat_id) = (self.project_id.clone(), self.chat_a.clone());
        let mut page = self.rt.load_chat_page(&project_id, &chat_id).unwrap();
        let turn = TurnProjection {
            conversation_target: true,
            attached_context: Vec::new(),
            session_action: None,
            command: None,
            id: turn.clone(),
            session_id: session.clone(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            ordinal: 1,
            state,
            revision: EntityRevision::new(1).unwrap(),
            created_at: 10,
            updated_at: 20,
            terminal_at: (state == TurnState::Completed).then_some(20),
            usage: None,
            terminal_reason: None,
            items: BoundedVec::default(),
            activities: BoundedVec::default(),
            browser_operations: BoundedVec::default(),
            browser_operations_collapsed: 0,
            session_activities: Vec::new(),
        };
        page.turns = BoundedVec::new("turns", vec![turn]).unwrap();
        self.state.update(self.vcx, |s, cx| {
            s.apply_chat_page_update(&project_id, &chat_id, page, true, cx);
        });
    }

    fn place(&mut self) -> (WorkbenchWindowMode, SurfacePage) {
        self.read(|s| (s.window_mode, s.surface_page))
    }
}

fn open_bench(cx: &mut TestAppContext) -> Bench<'_> {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui::shell::register_keybindings(cx);
    });
    let base = std::env::temp_dir().join(format!("sage-surface-{}", uuid::Uuid::new_v4()));
    let repo = base.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    let project = rt.create_project(&repo).unwrap().project.unwrap();
    let project_id = project.id.clone();
    let chat_a = rt.create_chat(&project_id).unwrap();
    let chat_b = rt.create_chat(&project_id).unwrap();
    let (state_rt, state_chat) = (rt.clone(), chat_a.clone());
    let state = cx.new(move |cx| {
        let mut s = WorkbenchState::new(state_rt);
        assert_eq!(s.window_mode, WorkbenchWindowMode::Surface, "new profile");
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.active_project = Some(project);
        s.select_chat(state_chat, cx);
        s
    });
    let view_state = state.clone();
    let (_view, vcx) = cx.add_window_view(move |w, cx| WorkbenchView::new(view_state, w, cx));
    vcx.simulate_resize(size(px(1440.0), px(900.0)));
    let mut bench = Bench {
        rt,
        state,
        project_id,
        chat_a,
        chat_b,
        vcx,
        base,
    };
    bench.settle();
    bench
}

#[gpui::test]
fn one_back_returns_to_the_surface_page_left_for_agent(cx: &mut TestAppContext) {
    use WorkbenchWindowMode::{Agent, Editor, Surface};
    let mut bench = open_bench(cx);
    let back = label("cmd-[", "alt-left");
    let forward = label("cmd-]", "alt-right");

    bench.press(label("cmd-1", "ctrl-1"));
    assert_eq!(bench.place(), (Surface, SurfacePage::Now));
    assert!(bench.vcx.debug_bounds("surface-page-now").is_some());
    bench.click("surface-rail-projects");
    bench.click("surface-rail-recents");
    assert!(bench.vcx.debug_bounds("surface-page-recents").is_some());
    bench.press(back);
    assert_eq!(bench.place(), (Surface, SurfacePage::Projects));

    bench.press(label("cmd-2", "ctrl-2"));
    assert_eq!(bench.place().0, Agent);
    bench.press(back);
    assert_eq!(bench.place(), (Surface, SurfacePage::Projects));

    bench.press(label("cmd-3", "ctrl-3"));
    assert_eq!(bench.place().0, Editor);
    bench.press(back);
    assert_eq!(bench.place(), (Surface, SurfacePage::Projects));

    let (state, project_id, chat_b) = (
        bench.state.clone(),
        bench.project_id.clone(),
        bench.chat_b.clone(),
    );
    state.update(bench.vcx, |s, cx| {
        assert!(s.open_chat_in_agent(&project_id, chat_b.clone(), cx));
    });
    bench.settle();
    assert_eq!(bench.place().0, Agent);
    bench.press(back);
    assert_eq!(bench.place(), (Surface, SurfacePage::Projects));
    bench.press(forward);
    assert_eq!(bench.place().0, Agent);
    assert_eq!(bench.read(|s| s.active_chat_id.clone()), Some(chat_b));
    bench.press(back);

    bench.press(label("cmd-n", "ctrl-n"));
    assert_eq!(bench.place().0, Agent);
    bench.press(back);
    assert_eq!(bench.place(), (Surface, SurfacePage::Projects));

    bench.click("surface-rail-apps");
    bench.click("surface-open-browser");
    assert_eq!(bench.place().0, Agent);
    bench.press(back);
    assert_eq!(bench.place(), (Surface, SurfacePage::Apps));

    bench.read(|s| s.flush_layout_persistence());
    let reopened = WorkbenchState::new(bench.rt.clone());
    assert_eq!(reopened.window_mode, Surface);
}

#[gpui::test]
fn a_new_thread_from_now_stays_there_unless_asked_to_open(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let state = bench.state.clone();
    state.update(bench.vcx, |s, cx| {
        s.harnesses = s.runtime.harness_definitions();
        for harness in &mut s.harnesses {
            harness.install_state = "available".into();
        }
        s.set_window_mode(WorkbenchWindowMode::Surface, cx);
    });
    bench.settle();
    assert!(bench.vcx.debug_bounds("now-welcome").is_some());

    bench.vcx.simulate_input("Fix the login test");
    bench.press("enter");
    assert_eq!(
        bench.place(),
        (WorkbenchWindowMode::Surface, SurfacePage::Now)
    );
    assert!(bench.vcx.debug_bounds("now-welcome").is_none());
    let sent = bench.read(|s| {
        let mut sends = s.pending_send_turns.values();
        sends.next().map(|send| send.display_text.clone())
    });
    assert_eq!(sent.as_deref(), Some("Fix the login test"));
    let chat_a = bench.chat_a.clone();
    assert_eq!(
        bench.read(|s| s.active_chat_id.clone()),
        Some(chat_a.clone())
    );

    bench.vcx.simulate_input("Rename the settings page");
    bench.press("ctrl-enter");
    assert_eq!(bench.place().0, WorkbenchWindowMode::Agent);
    let opened = bench.read(|s| s.active_chat_id.clone()).unwrap();
    assert!(opened != chat_a && bench.read(|s| s.pending_send_turns.contains_key(&opened)));
}

#[gpui::test]
fn a_new_thread_opens_in_agent_when_settings_say_so(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    bench.state.update(bench.vcx, |s, _| {
        s.harnesses = s.runtime.harness_definitions();
        for harness in &mut s.harnesses {
            harness.install_state = "available".into();
        }
    });
    bench.press(label("cmd-,", "ctrl-,"));
    bench.click("settings-nav-surface");
    bench.click("surface-send-opens-agent");
    bench.click("surface-rail-now");
    bench.vcx.simulate_input("Fix the login test");
    bench.press("enter");
    assert_eq!(bench.place().0, WorkbenchWindowMode::Agent);
    let opened = bench.read(|s| s.active_chat_id.clone()).unwrap();
    assert!(bench.read(|s| s.pending_send_turns.contains_key(&opened)));
}

#[gpui::test]
fn chat_finished_behind_surface_stays_unread_until_agent_shows_it(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let turn = SageTurnId::parse(uuid::Uuid::new_v4().to_string()).unwrap();
    let session = SageAgentSessionId::parse(uuid::Uuid::new_v4().to_string()).unwrap();
    bench.press(label("cmd-1", "ctrl-1"));
    let read_before = bench.read_through();

    bench.project_turn(&turn, &session, TurnState::Running);
    bench.project_turn(&turn, &session, TurnState::Completed);
    assert_eq!(bench.read_through(), read_before);

    bench.press(label("cmd-n", "ctrl-n"));
    assert_eq!(bench.read_through(), read_before);
    bench.press(label("cmd-1", "ctrl-1"));

    let (state, project_id, chat_b) = (
        bench.state.clone(),
        bench.project_id.clone(),
        bench.chat_b.clone(),
    );
    state.update(bench.vcx, |s, cx| {
        assert!(s.open_chat_in_agent(&project_id, chat_b, cx));
    });
    assert_eq!(bench.read_through(), read_before);

    let (project_id, chat_a) = (bench.project_id.clone(), bench.chat_a.clone());
    state.update(bench.vcx, |s, cx| {
        assert!(s.open_chat_in_agent(&project_id, chat_a, cx));
    });
    assert!(bench.read_through() > read_before);
}

#[gpui::test]
fn settings_open_from_every_level_and_escape_goes_back(cx: &mut TestAppContext) {
    use WorkbenchWindowMode::{Agent, Editor, Surface};
    let mut bench = open_bench(cx);
    let settings = label("cmd-,", "ctrl-,");

    bench.press(settings);
    assert_eq!(bench.place(), (Surface, SurfacePage::Settings));
    bench.press(settings);
    bench.press("escape");
    assert_eq!(bench.place().0, Agent);
    assert_eq!(
        bench.read(|s| s.active_chat_id.clone()),
        Some(bench.chat_a.clone())
    );

    bench.press(label("cmd-shift-p", "ctrl-shift-p"));
    assert_eq!(
        bench.read(|s| s.overlay),
        Some(ActiveOverlay::CommandPalette)
    );
    bench.press(settings);
    assert_eq!(bench.read(|s| s.overlay), None);
    assert_eq!(bench.place(), (Surface, SurfacePage::Settings));
    bench.press("escape");
    assert_eq!(bench.place().0, Agent);

    bench.press(label("cmd-1", "ctrl-1"));
    bench.click("surface-rail-projects");
    bench.press(settings);
    assert_eq!(bench.place(), (Surface, SurfacePage::Settings));
    bench.press("escape");
    assert_eq!(bench.place(), (Surface, SurfacePage::Projects));

    bench.press(label("cmd-3", "ctrl-3"));
    bench.press(settings);
    assert_eq!(bench.place().0, Editor);
    assert_eq!(
        bench.read(|s| s.active_editor_tab_id.clone()).as_deref(),
        Some("settings")
    );
    bench.click("editor-sage-settings");
    assert_eq!(bench.place(), (Surface, SurfacePage::Settings));
    bench.press("escape");
    assert_eq!(bench.place().0, Editor);
}

#[gpui::test]
fn the_editor_settings_tab_finds_changes_and_resets_an_option(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    bench.press(label("cmd-3", "ctrl-3"));
    let settings = label("cmd-,", "ctrl-,");
    bench.press(settings);
    let tab_size = |bench: &mut Bench| {
        bench.read(|s| s.editor_settings.get("editor.tabSize") == Some(&EditorValue::Int(8)))
    };
    bench.vcx.simulate_input("tab size");
    bench.settle();
    assert!(!bench.shows("option-editor.fontSize-false"));
    let field = "option-choice-editor.tabSize";
    bench.click(field);
    let field = bench.vcx.debug_bounds(field).unwrap();
    let menu = bench.vcx.debug_bounds("editor-option-choices").unwrap();
    assert!((menu.left() - field.left()).abs() <= px(1.0));
    assert!(menu.top() >= field.bottom());
    bench.press("up enter");
    assert!(tab_size(&mut bench));

    bench.press(label("cmd-1", "ctrl-1"));
    bench.press(label("cmd-3", "ctrl-3"));
    bench.press(label("cmd-a", "ctrl-a"));
    bench.vcx.simulate_input("@modified");
    bench.settle();
    assert!(!bench.shows("option-toggle-editor.wordWrap"));
    bench.click("option-choice-editor.tabSize");
    bench.press("escape");
    bench.tab_and_press_enter(1);
    bench.press("down enter");
    assert!(!tab_size(&mut bench), "reset from the gear menu");
    assert!(!bench.shows("option-editor.tabSize-true"));

    let bar = "editor-activity-bar";
    let place = |bench: &mut Bench| bench.vcx.debug_bounds(bar).unwrap();
    let left = place(&mut bench);
    bench.right_click(bar);
    bench.press("down enter");
    assert!(place(&mut bench).size.width < left.size.width);
    bench.right_click(bar);
    bench.press("down down enter");
    assert!(place(&mut bench).left() > left.right() * 4.0);

    bench.press(settings);
    bench.press(label("cmd-a", "ctrl-a"));
    bench.vcx.simulate_input("files: file");
    bench.settle();
    bench.click("option-patterns");
    bench.press("end");
    bench.vcx.simulate_input(", *.log");
    bench.state.update(bench.vcx, |state, cx| {
        state.save_editor_setting("editor.wordWrap", true.into(), cx);
    });
    bench.press("enter");
    let excluded = bench.read(|s| s.editor_settings["files.exclude"].clone());
    assert!(matches!(excluded, EditorValue::Globs(globs) if globs.contains(&"*.log".to_owned())));
}

#[gpui::test]
fn surface_settings_change_the_sidebar_and_survive_a_restart(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    bench.press(label("cmd-,", "ctrl-,"));
    bench.click("settings-nav-surface");

    let closed = bench.vcx.debug_bounds("surface-rail-now").unwrap();
    bench.click("surface-show-labels-knob");
    let open = bench.vcx.debug_bounds("surface-rail-now").unwrap();
    assert!(open.size.width > closed.size.width * 4.0);

    assert!(bench.vcx.debug_bounds("surface-usage-Claude").is_some());
    bench.click("surface-usage-rings-knob");
    bench.click("surface-request-notices-knob");
    assert!(bench.vcx.debug_bounds("surface-usage-Claude").is_none());

    let reopened = WorkbenchState::new(bench.rt.clone());
    assert!(reopened.surface_prefs.show_labels);
    assert!(!reopened.surface_prefs.usage_rings);
    assert!(reopened.surface_prefs.recent_results);
    assert!(!reopened.surface_prefs.request_notices);

    bench.press(label("cmd-b", "ctrl-b"));
    let reopened = WorkbenchState::new(bench.rt.clone());
    assert!(!reopened.surface_prefs.show_labels);
}

#[gpui::test]
fn every_settings_page_opens_in_surface_and_search_finds_it(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    bench.press(label("cmd-,", "ctrl-,"));
    for page in [
        "settings-nav-appearance",
        "settings-nav-surface",
        "settings-nav-shortcuts",
        "settings-nav-resources",
        "settings-nav-data",
        "settings-nav-harnesses",
        "settings-nav-chats",
        "settings-nav-voice",
        "settings-nav-browser",
        "settings-nav-passwords",
        "settings-nav-editor",
    ] {
        bench.click(page);
        assert!(bench.read(|s| s.settings_page_open()), "{page}");
    }

    bench.click("settings-search");
    bench.vcx.simulate_input("usage rings");
    bench.settle();
    assert!(bench.vcx.debug_bounds("settings-nav-surface").is_some());
    assert!(bench.vcx.debug_bounds("settings-nav-voice").is_none());
    assert!(bench.vcx.debug_bounds("surface-usage-rings-knob").is_some());
    bench.press("escape");
    assert_eq!(bench.place().0, WorkbenchWindowMode::Agent);

    let state = bench.state.clone();
    state.update(bench.vcx, |s, cx| {
        s.set_window_mode(WorkbenchWindowMode::Editor, cx);
        s.open_settings_section(SettingsSection::Voice, cx);
    });
    bench.settle();
    assert!(bench.read(|s| s.settings_page_open()));
    assert!(
        bench.shows("settings-nav-voice"),
        "a link clears the search"
    );
}

#[gpui::test]
fn escape_after_deleting_old_chats_never_opens_a_deleted_chat(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    bench
        .rt
        .database()
        .connection()
        .execute("UPDATE chats SET updated_at = 1", [])
        .unwrap();
    bench.press(label("cmd-,", "ctrl-,"));
    bench.click("settings-nav-data");
    bench.click("stale-preview-btn");
    bench.press("escape");
    assert!(bench.read(|s| s.settings_page_open()));
    assert!(bench.vcx.debug_bounds("stale-confirm-delete").is_none());

    bench.click("stale-preview-btn");
    bench.click("stale-confirm-delete");
    let deleted = [bench.chat_a.clone(), bench.chat_b.clone()];
    bench.press("escape");
    assert_eq!(
        bench.place(),
        (WorkbenchWindowMode::Surface, SurfacePage::Now)
    );
    bench.read(|s| {
        assert!(s.chat_load_errors.is_empty());
        assert!(
            !deleted
                .iter()
                .any(|id| s.active_chat_id.as_ref() == Some(id))
        );
    });
}

#[gpui::test]
fn escape_closes_open_settings_parts_first_and_keeps_typed_text(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    bench.vcx.simulate_resize(size(px(1440.0), px(4000.0)));
    bench.press(label("cmd-,", "ctrl-,"));
    bench.click("settings-nav-browser");
    bench.click("browser-open-clear-data");
    assert!(bench.vcx.debug_bounds("browser-clear-data-modal").is_some());

    bench.click("settings-nav-harnesses");
    bench.click("custom-acp-open-form");
    bench.click("Display Name");
    bench.vcx.simulate_input("Half typed");
    bench.press("escape");
    assert!(bench.read(|s| s.settings_page_open()));
    assert!(bench.vcx.debug_bounds("custom-acp-save").is_none());
    bench.press("escape");
    assert_eq!(bench.place().0, WorkbenchWindowMode::Agent);
    bench.press(label("cmd-,", "ctrl-,"));
    bench.click("custom-acp-open-form");
    bench.click("Display Name");
    bench.press(label("cmd-a", "ctrl-a"));
    bench.press(label("cmd-c", "ctrl-c"));
    let copied = bench.vcx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("Half typed"));
    bench.press("escape");

    bench.click("settings-nav-browser");
    bench.press("escape");
    assert!(bench.read(|s| s.settings_page_open()));
    assert!(bench.vcx.debug_bounds("browser-clear-data-modal").is_none());
    bench.press("escape");
    assert_eq!(bench.place().0, WorkbenchWindowMode::Agent);
}

#[gpui::test]
fn threads_lists_every_chat_and_keeps_its_place_after_agent(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let other_repo = bench.base.join("other");
    std::fs::create_dir_all(&other_repo).unwrap();
    let other = bench
        .rt
        .create_project(&other_repo)
        .unwrap()
        .project
        .unwrap();
    let project_id = bench.project_id.clone();
    bench.rt.switch_project(&project_id).unwrap();
    bench.seed_chats(&project_id, "here", 60);
    bench.seed_chats(&other.id, "there", 60);
    bench.open_threads();
    let listed = bench.read(|s| s.thread_list().rows().len());
    assert_eq!(listed, 120, "untouched drafts are not listed");
    assert_eq!(bench.row_top("there-1"), None);

    bench.press("/");
    bench.vcx.simulate_input("there");
    bench.settle();
    assert_eq!(bench.row_top("here-60"), None);
    bench.press("enter");
    bench.press("end");
    let last = bench
        .row_top("there-1")
        .expect("the oldest match is reachable");
    bench.press("enter");
    assert_eq!(bench.place().0, WorkbenchWindowMode::Agent);
    let active = bench.read(|s| s.active_chat_id.clone());
    assert_eq!(active.as_deref(), Some("there-1"));
    bench.state.update(bench.vcx, |s, _| s.reload_bootstrap());
    let active = bench.read(|s| s.active_chat_id.clone());
    assert_eq!(active.as_deref(), Some("there-1"));

    bench.press(label("cmd-[", "alt-left"));
    assert_eq!(
        bench.place(),
        (WorkbenchWindowMode::Surface, SurfacePage::Threads)
    );
    assert_eq!(bench.row_top("there-1"), Some(last));
    bench.press("home");
    assert_eq!(bench.row_top("there-1"), None);
    assert!(bench.row_top("there-60").is_some());
    bench.press("/");
    bench.press("escape");
    assert!(bench.row_top("here-60").is_some());
}

#[gpui::test]
fn threads_shows_subagents_and_moves_done_threads_away(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    let [gone, below, parent, agent] = [(); 4].map(|()| bench.rt.create_chat(&project_id).unwrap());
    {
        let conn = bench.rt.database().write_connection().unwrap();
        for (at, chat) in [(1, &gone), (2, &below), (3, &parent)] {
            conn.execute(
                "UPDATE chats SET title='Thread '||?1,updated_at=?1 WHERE id=?2",
                (at, chat),
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO delegated_subthreads(child_chat_id,project_id,parent_chat_id,
               root_chat_id,depth,lifecycle,created_at,updated_at)
             VALUES(?1,?2,?3,?3,1,'completed',1,1)",
            [&agent, &project_id, &parent],
        )
        .unwrap();
    }
    bench.chat_changed(&project_id, &parent);
    bench.open_threads();
    assert_eq!(bench.row_top(&agent), None);
    let folded = bench.row_top(&below).unwrap();
    bench.click_on_thread(&parent, "expand");
    assert!(bench.row_top(&agent).is_some());
    assert_eq!(bench.row_top(&below), Some(folded + 45.0));

    bench.click_on_thread(&below, "done");
    assert_eq!(bench.row_top(&below), None);
    assert!(bench.read(|s| s.done_chat_ids.contains(&below)));
    bench.click("threads-filter-done");
    assert!(bench.row_top(&below).is_some());
    assert_eq!(bench.row_top(&parent), None);
    bench.click_on_thread(&below, "more");
    bench.click("threads-menu-reopen");
    assert_eq!(bench.row_top(&below), None);
    bench.click("threads-filter-all");
    assert!(bench.row_top(&below).is_some());
    assert!(bench.row_top(&agent).is_some());

    let menu: &'static str = format!("threads-pop-{gone}").leak();
    bench.click_on_thread(&gone, "more");
    assert!(bench.vcx.debug_bounds(menu).is_some());
    bench.press("escape");
    assert!(bench.vcx.debug_bounds(menu).is_none());
    bench.click_on_thread(&gone, "more");
    bench.click("threads-menu-archive");
    bench
        .vcx
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    bench.settle();
    assert_eq!(bench.row_top(&gone), None);

    bench.click(format!("thread-row-{agent}").leak());
    let place = bench.place().0;
    assert_eq!(place, WorkbenchWindowMode::Agent);
    let active = bench.read(|s| s.active_chat_id.clone());
    assert_eq!(active.as_deref(), Some(&*parent));
}

#[gpui::test]
fn done_still_works_after_hundreds_of_done_chats(cx: &mut TestAppContext) {
    let bench = open_bench(cx);
    let chat = bench.chat_a.clone();
    bench.state.update(bench.vcx, |s, cx| {
        for index in 0..600 {
            s.set_done(&format!("chat-{index}"), true, cx);
        }
        s.set_done(&chat, true, cx);
        assert!(s.done_chat_ids.contains(&chat));
        assert_eq!(s.runtime.done_chat_ids().len(), 601);
        assert!(s.toasts.is_empty());
    });
}

#[gpui::test]
fn double_click_on_done_marks_one_thread(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 3);
    bench.open_threads();
    bench.hover_thread("t-3");
    bench.double_click("thread-done-t-3");
    assert_eq!(bench.done(), ["t-3"]);
    assert!(bench.row_top("t-2").is_some());
}

#[gpui::test]
fn the_thread_menu_renames_and_moves_a_thread(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 3);
    let other_repo = bench.base.join("other");
    std::fs::create_dir_all(&other_repo).unwrap();
    let other = bench.rt.create_project(&other_repo).unwrap();
    let other = other.project.unwrap().id;
    bench.rt.switch_project(&project_id).unwrap();
    bench.state.update(bench.vcx, |s, _| s.reload_bootstrap());
    bench.open_threads();

    for (end, title) in [("escape", "t 2"), ("enter", "t 2 1 / x")] {
        bench.click_on_thread("t-2", "more");
        bench.click("threads-menu-rename");
        bench.press("end");
        bench.press("space 1 space / space x");
        bench.press(end);
        assert!(!bench.shows("threads-pop-t-2"));
        assert_eq!(bench.listed("t-2").0, title);
    }
    bench.press("home");
    bench.tab_and_press_enter(2);
    assert_eq!(bench.done(), ["t-3"], "the list has the keyboard again");

    bench.click_on_thread("t-2", "more");
    bench.click("threads-menu-move");
    bench.click(format!("threads-move-{project_id}").leak());
    bench.click("threads-menu-back");
    assert!(bench.shows("threads-menu-rename"));
    let side_thread = bench.rt.create_side_thread(&project_id, "t-2").unwrap();
    bench.chat_changed(&project_id, "t-2");
    bench.click("threads-menu-move");
    bench.click(format!("threads-move-{other}").leak());
    assert!(!bench.shows("threads-pop-t-2"));
    assert_eq!(bench.listed("t-2").1, other);
    let thread_of_side = |s: &WorkbenchState| {
        let thread = &s.thread_of_chat(&side_thread)?.thread;
        Some((thread.thread_id.clone(), thread.project_id.clone()))
    };
    assert_eq!(
        bench.read(thread_of_side),
        Some(("t-2".into(), other.clone()))
    );

    bench.state.update(bench.vcx, |s, cx| {
        assert!(s.open_chat_in_agent(&other, "t-2".into(), cx));
        s.move_thread(&other, &project_id, "repo", &side_thread, cx);
    });
    bench.settle();
    let active_project = |s: &WorkbenchState| s.active_project.as_ref().map(|p| p.id.clone());
    assert_eq!(bench.read(active_project), Some(other.clone()));
    assert_eq!(
        bench.read(|s| s.active_chat_id.clone()).as_deref(),
        Some("t-2")
    );
    bench.press(label("cmd-1", "ctrl-1"));

    bench.click("surface-rail-recents");
    bench.click("surface-more-t-2");
    bench.click("threads-menu-rename");
    bench.press("end");
    bench.press("y enter");
    assert_eq!(bench.listed("t-2"), ("t 2 1 / xy".to_owned(), other));
}

#[gpui::test]
fn threads_can_show_pull_requests_only_and_sort_by_date_created(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 3);
    let conn = bench.rt.database().write_connection().unwrap();
    let newest = "UPDATE chats SET updated_at=9 WHERE id='t-1'";
    conn.execute(newest, []).unwrap();
    drop(conn);
    bench.chat_changed(&project_id, "t-1");
    bench.open_threads();
    assert!(bench.row_top("t-1") < bench.row_top("t-3"));

    bench.click("threads-order");
    bench.click("threads-order-created");
    assert!(bench.row_top("t-3") < bench.row_top("t-2"));
    assert!(bench.row_top("t-2") < bench.row_top("t-1"));
    let saved = bench.rt.settings().sidebar_inbox_prefs().unwrap();
    assert_eq!(saved.1, "created");

    bench.click("threads-order");
    bench.click("threads-has-pull-request");
    assert!(bench.shows("threads-no-match"));
    bench.state.update(bench.vcx, |s, cx| {
        let linked = PullRequestRecord::default();
        s.chat_pull_requests.insert("t-2".into(), vec![linked]);
        s.pr_revision += 1;
        cx.notify();
    });
    bench.settle();
    assert!(bench.row_top("t-2").is_some());
    assert_eq!(bench.row_top("t-3"), None);

    bench.click("threads-order");
    bench.click("threads-has-pull-request");
    assert!(bench.row_top("t-3") < bench.row_top("t-2"));
}

#[gpui::test]
fn projects_open_their_threads_and_can_be_removed(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let [full, empty] = ["full", "empty"].map(|name| {
        let repo = bench.base.join(name);
        std::fs::create_dir_all(&repo).unwrap();
        bench.rt.create_project(&repo).unwrap().project.unwrap().id
    });
    bench.seed_chats(&full, "f", 3);
    let here = bench.project_id.clone();
    bench.seed_chats(&here, "h", 2);
    bench.state.update(bench.vcx, |s, _| s.reload_bootstrap());
    bench.open_threads();
    bench.press("/");
    bench.vcx.simulate_input("an old search");
    bench.settle();
    bench.click("surface-rail-projects");

    bench.click(format!("surface-row-{full}").leak());
    assert_eq!(bench.place().1, SurfacePage::Threads);
    assert!(bench.row_top("f-1").is_some());

    assert_eq!(bench.row_top("h-1"), None, "only this project's threads");
    bench.press(label("cmd-[", "alt-left"));
    assert_eq!(bench.place().1, SurfacePage::Projects);

    bench.click(format!("surface-row-{empty}").leak());
    assert_eq!(bench.place().0, WorkbenchWindowMode::Agent);
    let project = bench.read(|s| s.active_project.as_ref().map(|p| p.id.clone()));
    assert_eq!(project.as_ref(), Some(&empty), "a new chat starts there");
    bench.press(label("cmd-[", "alt-left"));

    let menu = format!("surface-pop-{full}");
    bench.click(format!("surface-more-{full}").leak());
    assert!(bench.shows(&menu));
    bench.press("escape");
    assert!(!bench.shows(&menu));
    bench.press("shift-f10");
    assert!(bench.shows(&menu));
    bench.press("up");
    bench.press("enter");
    let keystroke = Keystroke::parse("enter").unwrap();
    bench.vcx.simulate_event(KeyUpEvent { keystroke });
    bench.settle();
    assert!(bench.shows("proj-rm-ok"), "Up starts at the last command");
    bench.press("escape");
    bench.press("enter");
    assert_eq!(bench.place().1, SurfacePage::Threads, "the row kept focus");
    bench.press("down");
    bench.press("shift-f10");
    assert!(bench.shows("threads-menu-open"));
    bench.press("escape");
    bench.press(label("cmd-[", "alt-left"));
    bench.click(format!("surface-more-{empty}").leak());
    bench.click("pa-rm");
    assert!(bench.page_row_top(&empty).is_some(), "it asks first");
    bench.click("proj-rm-ok");
    assert_eq!(bench.page_row_top(&empty), None);
    assert!(bench.page_row_top(&full).is_some());
}

#[gpui::test]
fn recents_pin_threads_and_archive_restores_or_deletes_them(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 4);
    bench.state.update(bench.vcx, |s, cx| {
        s.reload_bootstrap();
        for chat in ["t-1", "t-2"] {
            assert!(s.open_chat_in_agent(&project_id, chat.into(), cx));
        }
    });
    bench.press(label("cmd-1", "ctrl-1"));
    bench.press(label("cmd-b", "ctrl-b"));
    bench.click("surface-rail-recents");
    let order = |bench: &mut Bench| {
        let mut rows: Vec<_> = ["t-1", "t-2", "t-3", "t-4"]
            .into_iter()
            .filter_map(|id| Some((bench.page_row_top(id)? as i32, id)))
            .collect();
        rows.sort_unstable();
        rows.into_iter().map(|(_, id)| id).collect::<Vec<_>>()
    };
    assert_eq!(order(&mut bench), ["t-2", "t-1", "t-4", "t-3"]);

    bench.double_click("surface-pin-t-3");
    assert_eq!(order(&mut bench), ["t-3", "t-2", "t-1", "t-4"]);
    bench.wait_for_refresh();
    assert_eq!(order(&mut bench), ["t-3", "t-2", "t-1", "t-4"]);
    assert!(bench.shows("surface-rail-pin-t-3"));

    bench.press("end");
    bench.press("shift-f10");
    bench.press("enter");
    let archive = SurfacePage::Archive;
    assert_eq!(
        bench.place().1,
        archive,
        "a row without a menu keeps the keys"
    );
    bench.press(label("cmd-[", "alt-left"));

    for chat in ["t-1", "t-2"] {
        bench.click(format!("surface-more-{chat}").leak());
        bench.click("threads-menu-archive");
        bench.wait_for_refresh();
    }
    assert_eq!(order(&mut bench), ["t-3", "t-4"]);
    bench.press("end");
    bench.press("enter");
    assert_eq!(bench.place().1, SurfacePage::Archive);
    assert_eq!(order(&mut bench), ["t-1", "t-2"]);

    bench.click("surface-restore-t-1");
    assert_eq!(order(&mut bench), ["t-2"]);
    bench.double_click("surface-delete-t-2");
    assert_eq!(order(&mut bench), ["t-2"], "it asks first");
    bench.press("escape");
    assert!(!bench.shows("archive-delete-t-2-ok"));
    bench.click("surface-delete-t-2");
    bench.click("archive-delete-t-2-ok");
    assert_eq!(order(&mut bench), [""; 0]);

    bench.press(label("cmd-[", "alt-left"));
    assert_eq!(bench.place().1, SurfacePage::Recents);
    bench.wait_for_refresh();
    assert_eq!(order(&mut bench), ["t-3", "t-1", "t-4"]);
    bench.click("surface-rail-pin-t-3");
    assert_eq!(bench.place().0, WorkbenchWindowMode::Agent);
    let active = bench.read(|s| s.active_chat_id.clone());
    assert_eq!(active.as_deref(), Some("t-3"));
}

#[gpui::test]
fn the_keyboard_reaches_the_message_box_buttons_and_the_project_list(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let here = bench.project_id.clone();
    for name in ["one", "two"] {
        let repo = bench.base.join(name);
        std::fs::create_dir_all(&repo).unwrap();
        bench.rt.create_project(&repo).unwrap();
    }
    bench.state.update(bench.vcx, |s, cx| {
        s.reload_bootstrap();
        s.harnesses = s.runtime.harness_definitions();
        for harness in &mut s.harnesses {
            harness.install_state = "available".into();
        }
        s.set_window_mode(WorkbenchWindowMode::Surface, cx);
    });
    bench.settle();

    bench.vcx.simulate_input("Fix ");
    bench.tab_and_press_enter(2);
    assert!(bench.shows("composer-pop-new-thread-Model"));
    bench.press("escape");
    bench.vcx.simulate_input("the ");
    bench.tab_and_press_enter(7);
    assert!(bench.shows("composer-pop-new-thread-Project"));
    bench.press("up up up");
    bench.press_enter();
    assert!(!bench.shows("composer-pop-new-thread-Project"));
    let project = bench.read(|s| s.active_project.as_ref().map(|p| p.id.clone()));
    assert!(project.is_some_and(|id| id != here));
    bench.vcx.simulate_input("test");
    bench.press("enter");
    let sent = bench.read(|s| {
        let mut sends = s.pending_send_turns.values();
        sends.next().map(|send| send.display_text.clone())
    });
    assert_eq!(
        sent.as_deref(),
        Some("Fix the test"),
        "menus return the keyboard"
    );

    let list = (WorkbenchWindowMode::Surface, SurfacePage::Projects);
    bench.click("surface-rail-projects");
    bench.vcx.update(|w, cx| w.focus_prev(cx));
    bench.vcx.update(|w, cx| w.focus_next(cx));
    bench.press("end enter");
    assert_ne!(bench.place(), list, "Tab reaches the rows");
    bench.press(label("cmd-1", "ctrl-1"));
    bench.click("surface-rail-projects");
    bench.vcx.update(|w, cx| w.focus_prev(cx));
    bench.click("surface-rail-projects");
    bench.press("end enter");
    assert_ne!(bench.place(), list, "opening the page again does too");
}

#[gpui::test]
fn settings_scroll_to_the_control_the_keyboard_reaches(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let height = 500.0;
    bench.vcx.simulate_resize(size(px(1000.0), px(height)));
    bench.state.update(bench.vcx, |s, cx| {
        s.open_settings_section(SettingsSection::Appearance, cx)
    });
    bench.settle();
    let last_switch_shows = |bench: &mut Bench| {
        let last = bench.vcx.debug_bounds("enr-branch").unwrap();
        last.top() > px(0.0) && last.bottom() < px(height)
    };
    assert!(!last_switch_shows(&mut bench));
    let reached = (0..80).any(|_| {
        bench.vcx.update(|w, cx| w.focus_next(cx));
        bench.settle();
        let keystroke = Keystroke::parse("tab").unwrap();
        bench.vcx.simulate_event(KeyUpEvent { keystroke });
        bench.settle();
        last_switch_shows(&mut bench)
    });
    assert!(reached);
}

#[gpui::test]
fn apps_open_beside_the_chat_and_can_be_unpinned(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    bench.press(label("cmd-1", "ctrl-1"));
    bench.press(label("cmd-b", "ctrl-b"));
    bench.click("surface-rail-recents");
    bench.click("surface-rail-apps");
    assert!(bench.shows("surface-open-browser"));
    bench.press(label("cmd-2", "ctrl-2"));
    assert_eq!(bench.place().0, WorkbenchWindowMode::Agent);
    bench.press(label("cmd-1", "ctrl-1"));

    let project_id = bench.project_id.clone();
    let url = "http://localhost:5173/";
    let (_, apps) = bench
        .rt
        .add_pinned_app("Preview", url, Some(&project_id))
        .unwrap();
    let id = apps[0].id.clone();
    bench.state.update(bench.vcx, |s, cx| {
        s.handle_backend_event(BackendEvent::PinnedAppsChanged, cx);
    });
    bench.settle();
    assert!(bench.shows(&format!("surface-rail-pin-{id}")));

    let tile: &'static str = format!("surface-app-{id}").leak();
    let at = bench.vcx.debug_bounds(tile).unwrap().center();
    bench
        .vcx
        .simulate_mouse_move(at, None, Modifiers::default());
    let early = |bench: &mut Bench<'_>| {
        bench.read(|s| {
            s.hovered_rail_pinned_app
                .as_ref()
                .map(|app| app.app_id.clone())
        })
    };
    assert_eq!(early(&mut bench).as_deref(), Some(id.as_str()));
    bench.click(tile);
    assert_eq!(bench.place().0, WorkbenchWindowMode::Agent);
    assert_eq!(early(&mut bench), None, "Agent has no tile to hover");
    let tab = bench.read(|s| {
        let tab = s.browser_tabs.last().unwrap();
        (tab.url.clone(), tab.pinned_app_id.clone())
    });
    assert_eq!(tab, (Some(url.to_owned()), Some(id.clone())));
    bench.press(label("cmd-[", "alt-left"));
    assert_eq!(bench.place().1, SurfacePage::Apps);

    bench.click(format!("surface-unpin-{id}").leak());
    assert!(!bench.shows(&format!("surface-app-{id}")));
    assert!(!bench.shows(&format!("surface-rail-pin-{id}")));
    assert_eq!(
        bench.place().1,
        SurfacePage::Apps,
        "unpinning opens nothing"
    );
}

#[gpui::test]
fn another_menu_forgets_the_project_about_to_be_removed(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let repo = bench.base.join("other");
    std::fs::create_dir_all(&repo).unwrap();
    let other = bench.rt.create_project(&repo).unwrap().project.unwrap().id;
    let here = bench.project_id.clone();
    bench.state.update(bench.vcx, |s, _| s.reload_bootstrap());
    bench.press(label("cmd-1", "ctrl-1"));
    bench.click("surface-rail-projects");

    bench.click(format!("surface-more-{other}").leak());
    bench.click("pa-rm");
    assert!(bench.shows("proj-rm-ok"));
    bench.right_click(format!("surface-row-{here}").leak());
    bench.right_click(format!("surface-row-{other}").leak());
    assert!(!bench.shows("proj-rm-ok"), "the menu starts over");
}

#[gpui::test]
fn board_moves_a_card_to_done_by_mouse_and_keyboard(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 3);
    bench.open_threads();
    bench.click("threads-filter-all");
    bench.click("threads-as-board");
    bench.vcx.simulate_resize(size(px(1800.0), px(900.0)));
    bench.settle();
    let sending = PendingSendSnapshot {
        raw_draft: "Go on".into(),
        attachments: Vec::new(),
        chips: Vec::new(),
    };
    for (sent, lane) in [(Some(sending), "lane-Running"), (None, "lane-Not started")] {
        bench.state.update(bench.vcx, |state, cx| {
            state.pending_sends = sent.map(|turn| ("t-3".into(), turn)).into_iter().collect();
            cx.notify();
        });
        bench.settle();
        assert!(bench.is_card_in("t-3", lane), "{lane}");
    }

    let done = bench.vcx.debug_bounds("lane-Done").unwrap().center();
    for escape in [true, false] {
        let card = bench.vcx.debug_bounds("thread-card-t-3").unwrap().center();
        let none = Modifiers::default();
        bench.vcx.simulate_mouse_down(card, MouseButton::Left, none);
        for at in [card + point(px(20.0), px(0.0)), done] {
            bench
                .vcx
                .simulate_mouse_move(at, Some(MouseButton::Left), none);
            bench.settle();
        }
        if escape {
            bench.press("escape");
        }
        bench.vcx.simulate_mouse_up(done, MouseButton::Left, none);
        bench.settle();
        assert_eq!(bench.done().is_empty(), escape);
    }
    assert!(bench.is_card_in("t-3", "lane-Done"));

    bench.press("shift-left");
    assert!(bench.done().is_empty());
    assert!(bench.is_card_in("t-3", "lane-Not started"));
    bench.press("down");
    bench.press("shift-right");
    assert_eq!(bench.done(), ["t-2"]);
    assert!(bench.is_card_in("t-2", "lane-Done"));
    bench.press("shift-f10");
    assert!(bench.shows("threads-menu-reopen"));
    bench.press("escape");

    bench.click("threads-grouping");
    bench.click("threads-grouping-By project");
    assert!(!bench.shows("threads-grouping-By project"));
    let lane = format!("lane-project-{project_id}").leak();
    assert!(bench.is_card_in("t-2", lane) && bench.is_card_in("t-3", lane));
}

#[gpui::test]
fn saved_view_brings_its_filters_back(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "apple", 1);
    bench.seed_chats(&project_id, "pear", 1);
    bench.open_threads();
    bench.click("threads-filter-all");
    bench.press("/");
    bench.vcx.simulate_input("pear");
    bench.settle();
    bench.click("threads-as-board");
    bench.click("threads-grouping");
    bench.click("threads-grouping-By project");
    bench.click("threads-saved-views");
    bench.press("p / [ 1 space s enter");
    let saved = bench.rt.settings().saved_thread_views().unwrap();
    assert_eq!(
        saved,
        [SavedThreadView {
            name: "p/[1 s".into(),
            status: "All".into(),
            project: None,
            query: "pear".into(),
            layout: "By project".into(),
            has_pull_request: false,
        }]
    );
    let views = |bench: &Bench<'_>| {
        let views = bench.rt.settings().saved_thread_views().unwrap();
        views.into_iter().map(|v| v.name).collect::<Vec<_>>()
    };
    bench.press("p / [ 1 space s enter");
    assert!(bench.shows("saved-views-replace-ok"), "a used name asks");
    bench.press("escape");
    assert!(!bench.shows("saved-views-replace-ok") && bench.shows("saved-views-name"));
    bench.press(label("cmd-a", "ctrl-a"));
    bench.press("b enter");
    bench.click("saved-view-rename-b");
    bench.press("p / [ 1 space s enter");
    assert!(bench.shows("saved-view-new-name"), "a used name is refused");
    assert_eq!(views(&bench), ["p/[1 s", "b"]);
    bench.press("escape");
    bench.click("saved-view-rename-b");
    bench.press("c enter");
    assert!(!bench.shows("saved-view-new-name"));
    assert_eq!(views(&bench), ["p/[1 s", "c"]);

    bench.press("escape");
    assert!(bench.vcx.debug_bounds("saved-views-name").is_none());
    bench.click("threads-as-list");

    bench.press("/");
    bench.press(label("cmd-a", "ctrl-a"));
    bench.press("backspace");
    assert!(bench.row_top("apple-1").is_some());
    bench.click("threads-saved-views");
    bench.click("saved-view-p/[1 s");
    assert!(!bench.shows("thread-card-apple-1"));
    assert!(bench.shows("thread-card-pear-1"));

    bench.click("threads-as-list");
    bench.click("threads-saved-views");
    bench.press("p / [ 1 space s enter");
    bench.click("saved-views-replace-ok");
    let saved = bench.rt.settings().saved_thread_views().unwrap();
    assert_eq!((saved.len(), saved[0].layout.as_str()), (2, "List"));
    bench.click("saved-view-delete-c");
    bench.press("escape");

    bench.click("threads-saved-views");
    bench.click("saved-view-delete-p/[1 s");
    assert!(bench.rt.settings().saved_thread_views().unwrap().is_empty());
}

#[gpui::test]
fn the_heading_in_agent_opens_the_thread_menu(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 1);
    bench.state.update(bench.vcx, |s, cx| {
        s.reload_bootstrap();
        assert!(s.select_chat_in_project(&project_id, "t-1".into(), cx));
    });
    bench.chat_changed(&project_id, "t-1");
    let menu = "threads-menu-rename";

    bench.right_click("thread-heading");
    assert!(bench.shows(menu));
    assert!(!bench.shows("threads-menu-open") && !bench.shows("threads-menu-side"));
    bench.press("escape");
    assert!(!bench.shows(menu));
    bench.press_enter();
    assert!(bench.shows(menu), "the button has the keyboard again");

    bench.click(menu);
    bench.press("a enter");
    assert!(!bench.shows(menu));
    assert_eq!(bench.listed("t-1").0, "a");
    bench.click("thread-more");
    bench.click("threads-menu-done");
    assert_eq!(bench.done(), ["t-1"]);
}

#[gpui::test]
fn a_side_thread_has_its_own_menu(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 1);
    let side_thread = bench.rt.create_side_thread(&project_id, "t-1").unwrap();
    bench.state.update(bench.vcx, |s, cx| {
        s.reload_bootstrap();
        assert!(s.select_chat_in_project(&project_id, "t-1".into(), cx));
    });
    bench.chat_changed(&project_id, "t-1");
    let row: &'static str = format!("thread-chat-{side_thread}").leak();
    let more: &'static str = format!("thread-more-{side_thread}").leak();

    bench.right_click(row);
    assert!(bench.shows("threads-menu-unread") && bench.shows("threads-menu-side"));
    assert!(!bench.shows("threads-menu-pin") && !bench.shows("threads-menu-done"));
    bench.press("escape");
    bench.press_enter();
    bench.click("threads-menu-rename");
    bench.press("a enter");
    assert_eq!(bench.listed("t-1").0, "t 1");
    assert_eq!(bench.read(|s| s.shown_chat_title(&side_thread)), "a");
    assert_eq!(
        bench.read(|s| s.active_chat_id.clone()).as_deref(),
        Some("t-1")
    );

    bench.click(more);
    bench.click("threads-menu-archive");
    bench.chat_changed(&project_id, "t-1");
    assert!(!bench.shows(row) && bench.shows("thread-heading"));
}

#[gpui::test]
fn hiding_the_sidebar_with_the_keyboard_in_it_keeps_the_shortcuts(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 1);
    bench.state.update(bench.vcx, |s, cx| {
        s.reload_bootstrap();
        assert!(s.select_chat_in_project(&project_id, "t-1".into(), cx));
    });
    bench.chat_changed(&project_id, "t-1");
    let sidebar_key = label("cmd-b", "ctrl-b");

    for (closes_menu, right_pane_fills) in [(true, false), (false, false), (true, true)] {
        bench.state.update(bench.vcx, |s, cx| {
            s.set_right_pane(right_pane_fills, right_pane_fills, cx);
        });
        bench.settle();
        bench.click("thread-more");
        if closes_menu {
            bench.press("escape");
        }
        bench.press(sidebar_key);
        assert!(!bench.shows("thread-heading"));
        bench.press(sidebar_key);
        assert!(bench.shows("thread-heading") && !bench.shows("threads-menu-rename"));
    }
    bench.press(label("cmd-1", "ctrl-1"));
    assert_eq!(bench.place().0, WorkbenchWindowMode::Surface);
}

#[gpui::test]
fn row_detail_switches_change_threads_and_peek_after_a_restart(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 2);
    let conn = bench.rt.database().write_connection().unwrap();
    conn.execute_batch(
        "PRAGMA foreign_keys=OFF;
         INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
           capabilities_json,state,residency,created_at,updated_at)
         SELECT 's',project_id,id,0,'agent',printf('%064d',0),'{}','ready','cold',1,1
         FROM chats WHERE id='t-2';
         INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
           client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
         SELECT 'turn',project_id,id,'s',1,0,'i','completed','correlated',1,1,1
         FROM chats WHERE id='t-2';
         PRAGMA foreign_keys=ON;",
    )
    .unwrap();
    drop(conn);
    bench.chat_changed(&project_id, "t-2");
    bench.state.update(bench.vcx, |s, cx| {
        let linked = PullRequestRecord {
            number: 7,
            body_preview: Some("What it does".into()),
            ..Default::default()
        };
        s.chat_pull_requests.insert("t-2".into(), vec![linked]);
        s.pr_revision += 1;
        cx.notify();
    });
    bench.open_threads();
    bench.click_on_thread("t-2", "peek");
    let details = [
        "thread-unread-t-2",
        "peek-pull-request-7",
        "peek-pull-request-text-7",
    ];
    assert!(details.iter().all(|detail| bench.shows(detail)));

    bench.state.update(bench.vcx, |s, cx| {
        let mut shown = s.sidebar_enrichment;
        shown.show_pr = false;
        s.set_sidebar_enrichment(shown, cx);
        s.sidebar_show_badges = false;
        s.persist_agent_rail_view();
        s.set_show_branches(false, cx);
    });
    bench.settle();
    assert!(!details.iter().any(|detail| bench.shows(detail)));
    let reopened = WorkbenchState::new(bench.rt.clone());
    assert!(!reopened.sidebar_enrichment.show_pr);
    assert!(!reopened.sidebar_show_badges && !reopened.sidebar_show_branches);
    assert!(reopened.sidebar_show_timestamps, "the others stay on");
}

#[gpui::test]
fn turns_of_hidden_chats_notify_and_the_outline_and_preview_can_be_off(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 2);
    let finish = |bench: &mut Bench<'_>, chat_id: &str, turns: std::ops::RangeInclusive<u32>| {
        let conn = bench.rt.database().write_connection().unwrap();
        conn.execute_batch(&format!(
            "PRAGMA foreign_keys=OFF;
             INSERT OR IGNORE INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,
               binding_digest,capabilities_json,state,residency,created_at,updated_at)
             VALUES('s-{chat_id}','{project_id}','{chat_id}',0,'agent',printf('%064d',0),'{PENDING_CAPABILITIES_JSON}',
               'ready','cold',1,1);
             WITH RECURSIVE n(i) AS (SELECT {} UNION ALL SELECT i+1 FROM n WHERE i<{})
             INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
               client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
             SELECT '{chat_id}-turn-'||i,'{project_id}','{chat_id}','s-{chat_id}',1,i,
               '{chat_id}-'||i,IIF(i IN (2,3,6),'failed','completed'),'correlated',i,i,i FROM n;
             PRAGMA foreign_keys=ON;",
            turns.start(),
            turns.end()
        ))
        .unwrap();
        for turn in turns {
            let ask = if turn == 2 || turn == 3 { 4 } else { turn };
            let prompt =
                format!(r#"{{"kind":"text","payload":{{"role":"user","text":"ask {ask}"}}}}"#);
            conn.execute(
                "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
                   origin,kind,lifecycle,external_item_id,payload_json,payload_bytes,payload_digest,
                   revision,created_at,updated_at,terminal_at)
                 SELECT 'item-'||id,project_id,chat_id,session_id,id,1,1,'primary','text',
                   'completed',id,?2,length(?2),?3,0,1,1,1 FROM turns WHERE id=?1",
                (
                    format!("{chat_id}-turn-{turn}"),
                    &prompt,
                    hex_digest(prompt.as_bytes()),
                ),
            )
            .unwrap();
        }
        conn.execute(
            "INSERT OR REPLACE INTO acp_session_usage(project_id,chat_id,session_id,turn_count,
               item_count,item_bytes,fact_count,fact_bytes,payload_bytes,revision)
             SELECT project_id,chat_id,session_id,COUNT(*),COUNT(*),SUM(payload_bytes),0,0,
               SUM(payload_bytes),1 FROM items WHERE chat_id=?1",
            [chat_id],
        )
        .unwrap();
        drop(conn);
        bench.chat_changed(&project_id, chat_id);
    };
    let notices = |bench: &mut Bench<'_>| {
        bench.read(|s| {
            let toasts = s.toasts.iter();
            toasts.map(|t| t.message.clone()).collect::<Vec<_>>()
        })
    };
    finish(&mut bench, "t-1", 1..=5);
    assert!(notices(&mut bench).is_empty(), "off unless chosen");
    bench.vcx.update(|window, _| window.activate_window());
    let chosen = NotificationPreference::BackgroundTurns;
    let settings = bench.rt.settings();
    settings.set_notification_preference(chosen).unwrap();
    finish(&mut bench, "t-1", 6..=6);
    assert_eq!(notices(&mut bench), ["The turn in t 1 failed"]);
    finish(&mut bench, "t-1", 7..=7);
    assert_eq!(notices(&mut bench), ["Agent finished a turn in t 1"]);
    let open = bench.read(|s| (s.toasts[0].id, s.toasts[0].action.clone().unwrap()));
    bench.state.update(bench.vcx, |s, cx| {
        s.run_message_action(open.0, &open.1, cx);
    });
    bench.settle();
    finish(&mut bench, "t-1", 8..=8);
    assert!(notices(&mut bench).is_empty(), "the open chat is in sight");
    let turn_8 = bench.read(|s| {
        let mut chats = s.all_chat_containers().flat_map(|p| &p.rail_chats);
        chats.find(|chat| chat.id == "t-1").unwrap().finished_at
    });
    assert_eq!(turn_8, Some(8));
    bench.press(label("cmd-3", "ctrl-3"));
    bench.state.update(bench.vcx, |s, cx| {
        s.editor_origin = Some(EditorOriginChat {
            project_id: project_id.clone(),
            chat_id: "t-1".into(),
            chat_title: "t 1".into(),
            scroll_y: None,
            following: true,
        });
        s.set_editor_chat_mode(EditorChatPopoverMode::Pill, cx);
    });
    finish(&mut bench, "t-1", 9..=9);
    assert_eq!(
        notices(&mut bench).len(),
        1,
        "a pill does not show the turn"
    );
    bench.press(label("cmd-2", "ctrl-2"));
    assert!(notices(&mut bench).is_empty(), "opened");

    let rail = "outline-rail-primary";
    bench.vcx.simulate_resize(size(px(1440.0), px(420.0)));
    bench.settle();
    assert!(bench.shows(rail) && !bench.shows("outline-primary-t-1-turn-2"));
    let top = |bench: &mut Bench<'_>, turn: &'static str| {
        bench.settle();
        bench.vcx.debug_bounds(turn).unwrap().top()
    };
    bench.click("outline-primary-t-1-turn-1");
    let first = top(&mut bench, "turn-row-t-1-turn-1");
    bench.click("outline-primary-t-1-turn-5");
    assert_eq!(top(&mut bench, "turn-row-t-1-turn-5"), first);
    bench.vcx.simulate_resize(size(px(1440.0), px(900.0)));
    let hover = |bench: &mut Bench<'_>| {
        let row = bench.vcx.debug_bounds("thread-heading").unwrap();
        for at in [point(px(700.0), px(400.0)), row.center()] {
            bench
                .vcx
                .simulate_mouse_move(at, None, Modifiers::default());
            bench.wait_for_refresh();
        }
        bench.shows("hover-overview")
    };
    assert!(hover(&mut bench));
    bench.state.update(bench.vcx, |s, cx| {
        let mut transcript = s.transcript_display;
        transcript.show_chat_outline = false;
        s.set_transcript_display(transcript, cx);
        let mut rows = s.sidebar_enrichment;
        rows.show_hover_overview = false;
        s.set_sidebar_enrichment(rows, cx);
    });
    bench.settle();
    assert!(!bench.shows(rail) && !hover(&mut bench));
}

#[gpui::test]
fn agent_lists_only_the_chats_of_the_open_thread(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 5);
    bench
        .rt
        .database()
        .write_connection()
        .unwrap()
        .execute_batch(&format!(
            "PRAGMA foreign_keys=OFF;
             INSERT INTO chat_lineage VALUES('{project_id}','t-2','{project_id}','t-1','s','t',
               'nativeFork',NULL,1);
             UPDATE workbench_tabs SET metadata_json='{{\"ephemeral\":true,\"parentChatId\":\"t-2\"}}'
             WHERE id='t-3';
             INSERT INTO delegated_subthreads(child_chat_id,project_id,parent_chat_id,root_chat_id,
               depth,lifecycle,created_at,updated_at)
             VALUES('t-4','{project_id}','t-1','t-1',1,'running',1,1);
             INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
               capabilities_json,state,residency,created_at,updated_at)
             SELECT 's-'||id,project_id,id,0,'agent',printf('%064d',0),'{{}}','ready','cold',1,1
             FROM chats WHERE id IN ('t-1','t-2');
             INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
               client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
             VALUES('turn-1','{project_id}','t-1','s-t-1',1,0,'i-1','completed','correlated',2,2,2),
               ('turn-2','{project_id}','t-2','s-t-2',1,0,'i-2','completed','correlated',1,1,1);
             PRAGMA foreign_keys=ON;"
        ))
        .unwrap();
    bench.chat_changed(&project_id, "t-1");
    bench.chat_changed(&project_id, "not-listed");
    let shown = |bench: &mut Bench<'_>| {
        let rows = [
            "thread-chat-t-2",
            "thread-chat-t-3",
            "thread-chat-t-4",
            "thread-chat-t-5",
        ];
        rows.map(|row| bench.vcx.debug_bounds(row).is_some())
    };
    let open = |bench: &mut Bench<'_>, chat_id: &str| {
        bench.state.update(bench.vcx, |s, cx| {
            s.select_chat(chat_id.to_owned(), cx);
        });
        bench.settle();
    };

    open(&mut bench, "t-4");
    assert_eq!(shown(&mut bench), [true, true, false, false]);
    for chat_id in ["t-1", "t-2", "t-3", "t-4"] {
        open(&mut bench, chat_id);
        bench.read(|s| assert_eq!(s.thread_title(Some(chat_id)), "t 1"));
        bench.click("thread-heading");
        assert_eq!(
            bench.read(|s| s.active_chat_id.clone()).as_deref(),
            Some("t-1"),
            "the heading opens the thread's own chat from {chat_id}"
        );
    }
    bench.state.update(bench.vcx, |s, cx| {
        let subagent = SubagentTranscriptRequest {
            parent_chat_id: "t-1".into(),
            item_id: "item".into(),
            child_thread_id: "child".into(),
            role_label: "Reader".into(),
            identity: sage_ui_model::resolve_native_identity(None, None, None, &[]),
            ui_state: sage_ui_model::SubagentUiState::Completed,
            state_reason: None,
            stalled: false,
        };
        s.open_subagent_transcript(subagent, cx);
        assert!(!s.subagent_stack.is_empty());
    });
    bench.click("thread-heading");
    assert!(bench.read(|s| s.subagent_stack.is_empty()));

    bench.read(|s| {
        let main_chat = s.chat_status("t-1");
        assert_eq!(main_chat, Some(Status::Running), "its subagent still runs");
        assert_eq!(s.chat_status("t-2"), Some(Status::Review));
    });
    bench.click("thread-chat-t-3");
    assert_eq!(
        bench.read(|s| s.active_chat_id.clone()).as_deref(),
        Some("t-3")
    );
    bench.click("thread-side-threads");
    assert_eq!(shown(&mut bench), [false; 4]);
    bench.click("thread-side-threads");
    for _ in 0..2 {
        bench.vcx.update(|window, cx| window.focus_next(cx));
    }
    bench.press_enter();
    assert_eq!(
        bench.read(|s| s.active_chat_id.clone()).as_deref(),
        Some("t-2"),
        "the rows are reachable with the keyboard"
    );

    open(&mut bench, "t-5");
    assert_eq!(shown(&mut bench), [false; 4]);
}

#[gpui::test]
fn new_side_threads_stay_in_their_thread_after_a_restart(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 2);
    bench.state.update(bench.vcx, |s, cx| {
        s.select_chat("t-1".to_owned(), cx);
    });
    bench.settle();

    let mut opened = Vec::new();
    for _ in 0..2 {
        bench.click("new-side-thread");
        let side_thread = bench.read(|s| s.active_chat_id.clone()).unwrap();
        bench.click("new-side-thread");
        assert_eq!(
            bench.read(|s| s.active_chat_id.clone()).as_ref(),
            Some(&side_thread),
            "an empty side thread is used again"
        );
        bench.state.update(bench.vcx, |s, cx| {
            s.set_composer_draft(&side_thread, "Not sent yet".into(), cx);
        });
        opened.push(side_thread);
    }
    let side_threads = |bench: &mut Bench<'_>| {
        bench.read(|s| {
            let row = s.thread_of_chat("t-1").unwrap();
            let side_chats = row.side_chats.iter();
            side_chats
                .map(|side| side.chat_id.clone())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(side_threads(&mut bench), opened);
    assert_eq!(opened.len(), 2);
    bench.read(|s| assert_eq!(s.thread_title(Some(&opened[1])), "t 1"));

    let renamed = bench
        .rt
        .rename_chat(&project_id, &opened[0], "Offline access");
    renamed.unwrap();
    bench.rt.database().purge_side_chats().unwrap();
    bench.state.update(bench.vcx, |s, _| s.reload_bootstrap());
    bench.chat_changed(&project_id, "t-1");
    assert_eq!(side_threads(&mut bench), opened);

    bench.chat_a.clone_from(&opened[1]);
    let (turn, session) = (SageTurnId::new(), SageAgentSessionId::new());
    bench.project_turn(&turn, &session, TurnState::Completed);
    bench.settle();
    bench.click("thread-link-t-1");
    assert_eq!(
        bench.read(|s| s.active_chat_id.clone()).as_deref(),
        Some("t-1")
    );
}

#[gpui::test]
fn a_new_side_thread_gets_no_more_access_than_its_main_chat(cx: &mut TestAppContext) {
    use SessionAccessMode::{Auto, Plan, ReadOnly};
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 1);
    let choose_claude = |bench: &mut Bench<'_>, chat_id: &str, access| {
        bench.state.update(bench.vcx, |s, cx| {
            let mut harnesses = s.runtime.harness_definitions();
            let is_claude = |id: Option<&str>| id == Some("claude-code-sdk");
            harnesses.retain(|h| is_claude(h.binding_id.as_deref()));
            let claude = harnesses[0].id.clone();
            s.harnesses = harnesses;
            s.select_harness_for_chat(chat_id, claude, cx);
            s.select_access_mode_for_chat(chat_id, access, cx);
            s.select_chat(chat_id.to_owned(), cx);
        });
        bench.settle();
    };
    let start_side_thread = |bench: &mut Bench<'_>| {
        bench.click("new-side-thread");
        bench.read(|s| s.active_chat_id.clone().unwrap())
    };
    let access =
        |bench: &mut Bench<'_>, id: &str| bench.read(|s| s.effective_access_mode_for(id, false));

    choose_claude(&mut bench, "t-1", Some(Plan));
    let first = start_side_thread(&mut bench);
    assert_eq!(access(&mut bench, &first), Plan);
    let saved = bench.rt.settings().chat_draft_access(&first).unwrap();
    assert_eq!(saved.map(|choice| choice.mode), Some(Plan));

    for (is_saved, expected) in [(true, Plan), (false, ReadOnly)] {
        if !is_saved {
            bench.rt.settings().clear_chat_draft_access("t-1").unwrap();
        }
        let state_rt = bench.rt.clone();
        bench.state = bench.vcx.new(|_| WorkbenchState::new(state_rt));
        let state = bench.state.clone();
        bench.vcx.update(|w, cx| {
            w.replace_root(cx, |w, cx| WorkbenchView::new(state, w, cx));
        });
        choose_claude(&mut bench, &first, Some(Auto));
        bench.chat_changed(&project_id, "t-1");
        let next = start_side_thread(&mut bench);
        assert_eq!(access(&mut bench, &next), expected);
    }
}

#[gpui::test]
fn a_new_chat_with_unsent_text_is_listed_and_keeps_its_agent(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    let type_in = |bench: &mut Bench<'_>, chat_id: &str, text: &str| {
        bench.state.update(bench.vcx, |s, cx| {
            s.set_composer_draft(chat_id, text.into(), cx);
        });
        for _ in 0..3 {
            bench.vcx.executor().advance_clock(Duration::from_secs(1));
            bench.settle();
        }
        bench.read(|s| s.thread_of_chat(chat_id).is_some())
    };
    let chat = bench.state.update(bench.vcx, |s, cx| {
        let chat = s.create_chat_in_project(&project_id, cx).unwrap();
        let claude = s.harnesses.iter().find(|h| h.id.starts_with("claude"));
        s.select_harness_for_chat(&chat, claude.unwrap().id.clone(), cx);
        chat
    });
    assert!(!type_in(&mut bench, &chat, ""));
    assert!(type_in(&mut bench, &chat, "Not sent"));

    let reopened = WorkbenchState::new(bench.rt.clone());
    let chosen = bench.read(|s| s.selection_for_chat(&chat));
    assert_eq!(reopened.selection_for_chat(&chat), chosen);
    assert!(!type_in(&mut bench, &chat, ""));
}

#[gpui::test]
fn new_chat_leaves_an_empty_side_thread_alone(cx: &mut TestAppContext) {
    let bench = open_bench(cx);
    let main_chat = bench.rt.create_private_chat().unwrap();
    let projects = bench.rt.bootstrap().unwrap().unscoped_chats;
    let private = projects.iter().map(|p| p.id.clone()).next().unwrap();
    let renamed = bench.rt.rename_chat(&private, &main_chat, "Plan a trip");
    renamed.unwrap();
    let side_thread = bench.rt.create_side_thread(&private, &main_chat).unwrap();
    let state_rt = bench.rt.clone();
    let state = bench.vcx.new(|_| WorkbenchState::new(state_rt));
    let new_chat = state.update(bench.vcx, |s, cx| {
        s.set_window_mode(WorkbenchWindowMode::Editor, cx);
        s.select_chat_in_project(&private, side_thread.clone(), cx);
        assert!(!s.thread_list().loaded());
        s.create_projectless_new_chat(cx);
        s.active_chat_id.clone().unwrap()
    });
    assert!(new_chat != side_thread && new_chat != main_chat);
}

#[gpui::test]
fn leaving_a_project_that_cannot_be_read_keeps_its_chats(cx: &mut TestAppContext) {
    let bench = open_bench(cx);
    let chats = || {
        let layout = bench.rt.database().project_layout(&bench.project_id);
        layout.unwrap().tabs.len()
    };
    let opened = chats();
    let other = bench.base.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let other = bench.rt.create_project(&other).unwrap().project.unwrap();
    bench.rt.switch_project(&bench.project_id).unwrap();
    let connection = bench.rt.database().write_connection().unwrap();
    connection
        .execute_batch(
            "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
               capabilities_json,state,residency,created_at,updated_at)
             SELECT 's-'||id,project_id,id,0,'sage-simulator',printf('%064d',0),'{}','ready','cold',1,1
             FROM chats;
             INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,
               artifact_digest,started_at)
             SELECT project_id,chat_id,id,1,'running',binding_digest,1 FROM agent_sessions;
             INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
               client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
             SELECT 't-'||id,project_id,chat_id,id,1,0,id,'completed','correlated',1,1,1
             FROM agent_sessions;
             INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
               origin,kind,lifecycle,payload_json,payload_bytes,payload_digest,created_at,
               updated_at,terminal_at)
             SELECT 'i-'||id,project_id,chat_id,session_id,id,1,0,'primary','text','completed',
               '{}',2,printf('%064d',0),1,1,1
             FROM turns;",
        )
        .unwrap();
    drop(connection);
    let unreadable = bench.rt.bootstrap().unwrap_err().to_string();
    assert!(unreadable.contains("missing field `role`"), "{unreadable}");
    bench
        .rt
        .rename_chat(&bench.project_id, &bench.chat_b, "Kept")
        .unwrap();

    bench.rt.switch_project(&other.id).unwrap();
    assert_eq!(chats(), opened);
}

#[gpui::test]
fn archive_undo_restore_and_delete_take_the_whole_thread(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 3);
    let create = || bench.rt.create_side_thread(&project_id, "t-1").unwrap();
    let [kept, archived_before] = [create(), create()];
    let connection = bench.rt.database().write_connection().unwrap();
    let fork = format!(
        "INSERT INTO chat_lineage VALUES('{project_id}','t-2','{project_id}','t-1','s','t',
           'nativeFork',NULL,1);"
    );
    connection
        .execute_batch(&format!(
            "PRAGMA foreign_keys=OFF;{fork}PRAGMA foreign_keys=ON;"
        ))
        .unwrap();
    drop(connection);
    let archive = bench.rt.archive_chat(&project_id, &archived_before);
    assert_eq!(archive.unwrap(), std::slice::from_ref(&archived_before));
    let in_thread = |bench: &mut Bench<'_>| {
        bench.chat_changed(&project_id, "t-1");
        let chats = |s: &WorkbenchState| Some(s.thread_of_chat("t-1")?.chat_ids.len());
        bench.read(chats)
    };
    bench.open_threads();
    assert_eq!(in_thread(&mut bench), Some(3));
    let archive_thread = |bench: &mut Bench<'_>| {
        bench.click_on_thread("t-1", "more");
        bench.click("threads-menu-archive");
        assert_eq!(in_thread(bench), None);
        let archived = bench.read(|s| {
            let shown = s.projects.iter().flat_map(|project| &project.rail_archived);
            let shown = shown.map(|chat| (chat.id.clone(), chat.other_chats));
            shown.collect::<Vec<_>>()
        });
        assert_eq!(archived.len(), 2, "{archived:?}");
        assert!(archived.contains(&("t-1".into(), 2)));
        assert!(archived.contains(&(archived_before.clone(), 0)));
    };

    archive_thread(&mut bench);
    bench
        .state
        .update(bench.vcx, |s, cx| s.restore_last_archived(cx));
    assert_eq!(in_thread(&mut bench), Some(3), "only what was archived");
    bench
        .rt
        .restore_chat(&project_id, &archived_before)
        .unwrap();
    assert_eq!(in_thread(&mut bench), Some(4), "it is back in its thread");
    bench
        .rt
        .archive_chat(&project_id, &archived_before)
        .unwrap();

    archive_thread(&mut bench);
    bench.click("surface-rail-recents");
    bench.press("end");
    bench.press("enter");
    bench.click("surface-restore-t-1");
    bench.open_threads();
    assert_eq!(in_thread(&mut bench), Some(3));

    bench.rt.archive_chat(&project_id, "t-2").unwrap();
    bench.rt.archive_chat(&project_id, "t-1").unwrap();
    let left = |bench: &Bench<'_>| {
        ["t-1", "t-2", &kept, &archived_before, "t-3"]
            .map(|id| sage_acp_store::chat_exists(bench.rt.database(), id).unwrap())
    };
    let refused = bench.rt.delete_archived_chat(&project_id, "t-1");
    assert!(refused.is_err(), "its fork was archived by itself");
    assert_eq!(left(&bench), [true; 5]);

    bench.rt.restore_chat(&project_id, "t-1").unwrap();
    bench.rt.restore_chat(&project_id, "t-2").unwrap();
    bench.state.update(bench.vcx, |s, cx| {
        s.set_composer_draft(&kept, "not sent yet".into(), cx);
    });
    archive_thread(&mut bench);
    let draft = |s: &WorkbenchState| s.composer_drafts.get(&kept).cloned();
    assert_eq!(bench.read(draft).as_deref(), Some("not sent yet"));
    bench.click("surface-rail-recents");
    bench.press("end");
    bench.press("enter");
    bench.click("surface-delete-t-1");
    bench.click("archive-delete-t-1-ok");
    assert_eq!(left(&bench), [false, false, false, true, true]);
    assert_eq!(bench.read(draft), None);
}

#[gpui::test]
fn a_renamed_thread_stays_named_beside_a_long_project_name(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let (project_id, chat_id) = (bench.project_id.clone(), bench.chat_a.clone());
    let turn = SageTurnId::parse(uuid::Uuid::new_v4().to_string()).unwrap();
    let session = SageAgentSessionId::parse(uuid::Uuid::new_v4().to_string()).unwrap();
    bench.project_turn(&turn, &session, TurnState::Completed);
    let renamed = bench
        .rt
        .rename_chat(&project_id, &chat_id, "Renamed thread");
    renamed.unwrap();
    bench.state.update(bench.vcx, |s, cx| {
        assert!(s.chat_pages.contains_key(&chat_id));
        s.reload_bootstrap();
        s.sidebar_collapsed = true;
        s.active_project.as_mut().unwrap().name = "A project with a long name".repeat(4);
        cx.notify();
    });
    bench.read(|s| assert_eq!(s.thread_title(Some(&chat_id)), "Renamed thread"));

    bench.vcx.simulate_resize(size(px(720.0), px(800.0)));
    bench.settle();
    let name = bench.vcx.debug_bounds("titlebar-thread-name").unwrap();
    let row = bench.vcx.debug_bounds("titlebar-thread").unwrap();
    assert!(name.size.width >= px(48.0) && name.right() <= row.right());
}

#[gpui::test]
fn typing_goes_on_after_every_change_of_level(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let chat = bench.chat_a.clone();
    let [surface, agent, editor] = [
        ("cmd-1", "ctrl-1"),
        ("cmd-2", "ctrl-2"),
        ("cmd-3", "ctrl-3"),
    ]
    .map(|(mac, other)| label(mac, other));
    let typed = |bench: &mut Bench<'_>, box_of: &str| {
        bench.vcx.simulate_input("a");
        bench.settle();
        bench.read(|s| s.composer_drafts.get(box_of).cloned().unwrap_or_default())
    };
    assert_eq!(typed(&mut bench, &chat), "a", "right after the start");
    for (round, from) in [(1, editor), (2, surface)] {
        bench.press(from);
        bench.press(agent);
        assert_eq!(typed(&mut bench, &chat), "a".repeat(round + 1));
        bench.press(editor);
        bench.press(surface);
        assert_eq!(typed(&mut bench, "__new_thread__"), "a".repeat(round));
    }
    bench.press(agent);
    bench.vcx.update(|window, cx| window.focus_next(cx));
    bench.press(editor);
    bench.press(agent);
    assert_eq!(typed(&mut bench, &chat), "aaaa", "left on a button");
}
