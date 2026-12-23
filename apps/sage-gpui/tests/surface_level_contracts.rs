use std::time::Duration;

use gpui::{
    AppContext as _, KeyUpEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    TestAppContext, VisualTestContext, point, px, size,
};
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, RuntimeEpoch, SageAgentSessionId, SageTurnId,
};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::TurnProjection;
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui::platform::label;
use sage_gpui::runtime::{BackendEvent, BackendRuntime};
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{ActiveOverlay, SettingsSection, SurfacePage, WorkbenchState};
use sage_gpui::ui::Status;
use sage_workbench_store::SavedThreadView;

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
    bench.press("enter");
    assert_eq!(bench.place().1, SurfacePage::Threads, "the row kept focus");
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
fn apps_open_beside_the_chat_and_can_be_unpinned(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    bench.press(label("cmd-1", "ctrl-1"));
    bench.press(label("cmd-b", "ctrl-b"));
    bench.click("surface-rail-apps");
    assert!(bench.shows("surface-open-browser"));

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

    bench.click(format!("surface-app-{id}").leak());
    assert_eq!(bench.place().0, WorkbenchWindowMode::Agent);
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
    assert!(bench.is_card_in("t-3", "lane-Not started"));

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

    bench.click("threads-grouping");
    bench.click("threads-grouping-By project");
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
    bench.click("threads-saved-views");
    bench.click("saved-views-name");
    bench.press("p / [ 1 space s enter");
    let saved = bench.rt.settings().saved_thread_views().unwrap();
    assert_eq!(
        saved,
        [SavedThreadView {
            name: "p/[1 s".into(),
            status: "All".into(),
            project: None,
            query: "pear".into(),
        }]
    );
    bench.press("escape");
    assert!(bench.vcx.debug_bounds("saved-views-name").is_none());

    bench.press("/");
    bench.press(label("cmd-a", "ctrl-a"));
    bench.press("backspace");
    assert!(bench.row_top("apple-1").is_some());
    bench.click("threads-saved-views");
    bench.click("saved-view-p/[1 s");
    assert_eq!(bench.row_top("apple-1"), None);
    assert!(bench.row_top("pear-1").is_some());

    bench.click("threads-saved-views");
    bench.click("saved-view-delete-p/[1 s");
    assert!(bench.rt.settings().saved_thread_views().unwrap().is_empty());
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
            "thread-chat-t-1",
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
    assert_eq!(shown(&mut bench), [true, true, true, false, false]);
    for (chat_id, name) in [
        ("t-1", None),
        ("t-2", Some("t 2")),
        ("t-3", Some("t 3")),
        ("t-4", Some("t 4")),
    ] {
        open(&mut bench, chat_id);
        bench.read(|s| {
            assert_eq!(s.thread_title(Some(chat_id)), "t 1");
            assert_eq!(s.name_in_thread(Some(chat_id)).as_deref(), name);
        });
    }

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
    assert_eq!(shown(&mut bench), [true, false, false, false, false]);
    bench.click("thread-side-threads");
    bench.vcx.update(|window, cx| window.focus_next(cx));
    bench.press_enter();
    assert_eq!(
        bench.read(|s| s.active_chat_id.clone()).as_deref(),
        Some("t-2"),
        "the rows are reachable with the keyboard"
    );

    open(&mut bench, "t-5");
    assert_eq!(shown(&mut bench), [false, false, false, false, true]);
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
