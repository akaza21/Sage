use gpui::{
    AppContext as _, KeyUpEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    TestAppContext, VisualTestContext, px, size,
};
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, RuntimeEpoch, SageAgentSessionId, SageTurnId,
};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::TurnProjection;
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui::platform::label;
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{ActiveOverlay, SettingsSection, SurfacePage, WorkbenchState};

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

    fn click(&mut self, selector: &'static str) {
        let bounds = self.vcx.debug_bounds(selector).expect(selector);
        self.vcx
            .simulate_click(bounds.center(), Modifiers::default());
        self.settle();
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

    bench.click("surface-open-in-agent");
    assert_eq!(bench.place().0, Agent);
    bench.press(back);
    assert_eq!(bench.place(), (Surface, SurfacePage::Projects));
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
fn surface_keeps_its_own_rail_opens_settings_and_survives_a_restart(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    bench.click("mode-toggle-surface");
    assert_eq!(bench.place().0, WorkbenchWindowMode::Surface);

    let agent_sidebar_collapsed = bench.read(|s| s.sidebar_collapsed);
    let closed = bench.vcx.debug_bounds("surface-rail-now").unwrap();
    bench.press(label("cmd-b", "ctrl-b"));
    let open = bench.vcx.debug_bounds("surface-rail-now").unwrap();
    assert!(open.size.width > closed.size.width * 4.0);
    assert_eq!(open.origin, closed.origin);
    assert_eq!(bench.read(|s| s.sidebar_collapsed), agent_sidebar_collapsed);

    bench.click("surface-rail-settings");
    assert!(bench.read(|s| s.settings_page_open()));
    bench.press("escape");
    assert_eq!(
        bench.place(),
        (WorkbenchWindowMode::Surface, SurfacePage::Now)
    );

    bench.read(|s| s.flush_layout_persistence());
    let reopened = WorkbenchState::new(bench.rt.clone());
    assert_eq!(reopened.window_mode, WorkbenchWindowMode::Surface);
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
fn returning_to_agent_marks_the_chat_it_shows_read(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    bench.press(label("cmd-1", "ctrl-1"));
    let read_before = bench.read_through();
    bench.press(label("cmd-2", "ctrl-2"));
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

    bench.press(label("cmd-,", "ctrl-,"));
    bench.state.update(bench.vcx, |s, _| {
        s.nav_history.clear();
        s.nav_cursor = 0;
    });
    bench.press("escape");
    assert_eq!(bench.place().0, WorkbenchWindowMode::Agent);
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
fn links_into_settings_clear_the_search_but_the_shortcut_keeps_it(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    bench.press(label("cmd-,", "ctrl-,"));
    bench.click("settings-search");
    bench.vcx.simulate_input("passwords");
    bench.settle();
    assert!(bench.vcx.debug_bounds("settings-nav-voice").is_none());
    bench.press("escape");
    bench.press(label("cmd-,", "ctrl-,"));
    assert!(bench.vcx.debug_bounds("settings-nav-voice").is_none());
    bench.press("escape");

    let state = bench.state.clone();
    state.update(bench.vcx, |s, cx| {
        s.open_settings_section(SettingsSection::Browser, cx);
    });
    bench.settle();
    assert!(bench.vcx.debug_bounds("settings-nav-voice").is_some());
    assert!(bench.vcx.debug_bounds("browser-open-clear-data").is_some());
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
    let at = bench.vcx.debug_bounds("thread-done-t-3").unwrap().center();
    for click_count in [1, 2] {
        bench.vcx.simulate_event(MouseDownEvent {
            position: at,
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        });
        bench.vcx.simulate_event(MouseUpEvent {
            position: at,
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        });
        bench.settle();
    }
    assert_eq!(bench.done(), ["t-3"]);
    assert!(bench.row_top("t-2").is_some());
}

#[gpui::test]
fn menu_closes_when_its_thread_leaves_the_list(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 3);
    bench.open_threads();
    bench.click_on_thread("t-2", "more");
    assert!(bench.vcx.debug_bounds("threads-pop-t-2").is_some());
    for done in [true, false] {
        bench
            .state
            .update(bench.vcx, |s, cx| s.set_done("t-2", done, cx));
        bench.settle();
        assert_eq!(bench.vcx.debug_bounds("threads-pop-t-2"), None);
    }
    bench.press("end");
    bench.press("enter");
    let active = bench.read(|s| s.active_chat_id.clone());
    assert_eq!(active.as_deref(), Some("t-1"));
}

#[gpui::test]
fn done_keeps_the_keyboard_in_the_list(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 3);
    bench.open_threads();
    bench.press("home");
    bench.vcx.update(|window, cx| window.focus_next(cx));
    bench.press("enter");
    let keystroke = Keystroke::parse("enter").unwrap();
    bench.vcx.simulate_event(KeyUpEvent { keystroke });
    bench.settle();
    assert_eq!(bench.done(), ["t-3"]);
    bench.press("down");
    bench.click("thread-done-t-1");
    assert_eq!(bench.done(), ["t-1", "t-3"]);
    bench.click("thread-done-t-2");
    assert_eq!(bench.row_top("t-2"), None);
    bench.press("/");
    bench.vcx.simulate_input("t");
    bench.settle();
    bench.click("threads-filter-all");
    bench.press("home");
    assert!(bench.row_top("t-3").is_some());
}
