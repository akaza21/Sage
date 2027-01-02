use std::time::Duration;

use gpui::{
    AppContext as _, KeyUpEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    TestAppContext, VisualTestContext, px, size,
};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_store::{PENDING_CAPABILITIES_JSON, hex_digest};
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui_core::platform::label;
use sage_gpui_core::runtime::{BackendEvent, BackendRuntime};
use sage_gpui_core::state::{
    EditorOriginChat, RightPaneLens, SettingsSection, SurfacePage, WorkbenchState,
};
use sage_gpui_shell::shell::{WorkbenchView, display_chat_title};
use sage_test_support::TestTempDir;
use sage_ui_model::EditorChatPopoverMode;
use sage_workbench_store::{NotificationPreference, SavedThreadView, WorkbenchStore as _};

struct Bench<'a> {
    rt: BackendRuntime,
    state: gpui::Entity<WorkbenchState>,
    project_id: String,
    chat_a: String,
    chat_b: String,
    vcx: &'a mut VisualTestContext,
    base: TestTempDir,
}

impl Drop for Bench<'_> {
    fn drop(&mut self) {
        self.rt.shutdown_background_workers();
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
        self.click(format!("{action}-{chat_id}").leak());
    }

    fn row_top(&mut self, chat_id: &str) -> Option<f32> {
        let selector: &'static str = format!("thread-row-{chat_id}").leak();
        let bounds = self.vcx.debug_bounds(selector)?;
        Some(f32::from(bounds.origin.y))
    }

    fn seed_chats(&mut self, project_id: &str, prefix: &str, count: i64) {
        let conn = self.rt.engine().database().write_connection().unwrap();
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
        self.vcx.executor().advance_clock(Duration::from_secs(1));
        self.settle();
        self.read(|s| {
            let mut rows = s.thread_list().rows().iter();
            let row = rows.find(|row| row.thread.thread_id == chat_id);
            let thread = &row.expect("listed").thread;
            let title = display_chat_title(&thread.title);
            (title, thread.project_id.clone())
        })
    }

    fn place(&mut self) -> (WorkbenchWindowMode, SurfacePage) {
        self.read(|s| (s.window_mode, s.surface_page))
    }
}

fn open_bench(cx: &mut TestAppContext) -> Bench<'_> {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui_shell::shell::register_keybindings(cx);
    });
    let base = TestTempDir::new("sage-surface");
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
    let (_view, vcx) = cx.add_window_view(move |w, cx| {
        WorkbenchView::new_with_titlebar(
            view_state,
            std::rc::Rc::new(sage_gpui_titlebar::render_titlebar),
            w,
            cx,
        )
    });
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
    let projects = (Surface, SurfacePage::Projects);

    bench.press(label("cmd-1", "ctrl-1"));
    assert_eq!(bench.place(), (Surface, SurfacePage::Now));
    bench.click("surface-rail-projects");
    bench.click("surface-rail-recents");
    bench.press(back);
    assert_eq!(bench.place(), projects);
    for (expected, shortcut) in [
        ((Agent, SurfacePage::Projects), label("cmd-2", "ctrl-2")),
        ((Editor, SurfacePage::Projects), label("cmd-3", "ctrl-3")),
        ((Surface, SurfacePage::Now), label("cmd-n", "ctrl-n")),
    ] {
        bench.press(shortcut);
        assert_eq!(bench.place().0, expected.0);
        if expected.0 == Surface {
            assert_eq!(bench.place().1, expected.1);
        }
        bench.press(back);
        assert_eq!(bench.place(), projects);
    }

    let (project_id, chat_b) = (bench.project_id.clone(), bench.chat_b.clone());
    bench.state.update(bench.vcx, |s, cx| {
        assert!(s.open_chat_in_agent(&project_id, chat_b.clone(), cx));
    });
    bench.press(back);
    assert_eq!(bench.place(), projects);
    bench.press(label("cmd-]", "alt-right"));
    assert_eq!(bench.place().0, Agent);
    assert_eq!(bench.read(|s| s.active_chat_id.clone()), Some(chat_b));
    bench.press(back);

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
fn settings_open_from_every_level_and_escape_goes_back(cx: &mut TestAppContext) {
    use WorkbenchWindowMode::{Agent, Editor, Surface};
    let mut bench = open_bench(cx);
    let settings = label("cmd-,", "ctrl-,");

    bench.press(label("cmd-shift-p", "ctrl-shift-p"));
    bench.press(settings);
    assert_eq!(bench.read(|s| s.overlay), None);
    assert_eq!(bench.place(), (Surface, SurfacePage::Settings));
    bench.press("escape");
    assert_eq!(bench.place().0, Agent);

    bench.press(label("cmd-1", "ctrl-1"));
    bench.click("surface-rail-projects");
    bench.press(settings);
    bench.press("escape");
    assert_eq!(bench.place(), (Surface, SurfacePage::Projects));

    bench.press(label("cmd-3", "ctrl-3"));
    bench.press(settings);
    assert_eq!(bench.place(), (Surface, SurfacePage::Settings));
    assert_eq!(
        bench.read(|s| s.requested_settings_section),
        Some(sage_gpui_core::state::SettingsSection::Editor)
    );
    bench.press("escape");
    assert_eq!(bench.place().0, Editor);
}

#[gpui::test]
fn the_welcome_setup_keeps_the_keyboard_and_survives_stray_clicks(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    bench.press(label("cmd-1", "ctrl-1"));
    let state = bench.state.clone();
    bench.vcx.update(|w, _| w.activate_window());
    let mut reached_continue = false;
    for tabs in 1..=16 {
        state.update(bench.vcx, |s, cx| s.open_onboarding(cx));
        bench.settle();
        for _ in 0..tabs {
            bench.vcx.update(|w, cx| w.focus_next(cx));
            bench.settle();
        }
        bench.press_enter();
        reached_continue |= bench.shows("onboard-back");
        let page = bench.place().1;
        let is_own_button = page == SurfacePage::Settings;
        assert!(
            is_own_button || page == SurfacePage::Now,
            "{tabs} tabs: {page:?}"
        );
        state.update(bench.vcx, |s, cx| {
            s.overlay = None;
            s.open_surface_page(SurfacePage::Now, cx);
        });
        bench.settle();
    }
    assert!(reached_continue);

    state.update(bench.vcx, |s, cx| {
        s.onboarding_completed = false;
        s.open_onboarding(cx);
    });
    bench.settle();
    bench.double_click("onboard-next");
    let outside = gpui::point(px(20.0), px(450.0));
    bench.vcx.simulate_click(outside, Modifiers::default());
    bench.settle();
    let before = bench.place();
    bench.press(label("cmd-2", "ctrl-2"));
    assert_eq!(bench.place(), before);
    assert!(bench.shows("onboard-back") && bench.shows("onboard-next"));
    assert!(!bench.read(|s| s.onboarding_completed));
}

#[gpui::test]
fn every_settings_page_opens(cx: &mut TestAppContext) {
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
    for (typed, page) in [
        ("reduce motion", "settings-nav-appearance"),
        ("conversation width", "settings-nav-appearance"),
        ("clear browsing", "settings-nav-browser"),
        ("stale", "settings-nav-data"),
        ("archived", "settings-nav-data"),
        ("setup wizard", "settings-nav-harnesses"),
        ("reading", "settings-nav-appearance"),
        ("voice", "settings-nav-voice"),
    ] {
        bench.click("settings-search");
        bench.press("secondary-a");
        bench.vcx.simulate_input(typed);
        bench.settle();
        assert!(bench.shows(page), "{typed}");
    }
    bench.press("escape");
    assert!(bench.read(|s| s.settings_page_open()));
    assert!(
        bench.shows("settings-nav-data"),
        "Escape clears the search first"
    );
    bench.press("escape");
    assert!(!bench.read(|s| s.settings_page_open()));
}

#[gpui::test]
fn escape_after_deleting_old_chats_never_opens_a_deleted_chat(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    bench
        .rt
        .engine()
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

    let page = bench.vcx.debug_bounds("surface-page-threads").unwrap();
    let empty_part = page.top_right() + gpui::point(px(-30.0), px(50.0));
    bench.vcx.simulate_click(empty_part, Modifiers::default());
    bench.settle();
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
}

#[gpui::test]
fn threads_shows_side_threads_not_subagents_and_moves_done_threads_away(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    let [below, parent, agent] = [(); 3].map(|()| bench.rt.create_chat(&project_id).unwrap());
    let side = bench.rt.create_side_thread(&project_id, &parent).unwrap();
    {
        let conn = bench.rt.engine().database().write_connection().unwrap();
        for (at, chat) in [(1, &below), (2, &parent), (3, &side)] {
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
            [&agent, &project_id, &below],
        )
        .unwrap();
    }
    bench.chat_changed(&project_id, &parent);
    bench.chat_changed(&project_id, &below);
    bench.open_threads();
    assert!(
        !bench.shows(&format!("thread-expand-{below}")),
        "delegated subagents must not surface on Surface -> Threads"
    );
    assert!(bench.shows(&format!("thread-host-{parent}")));
    assert_eq!(bench.row_top(&side), None);
    assert_eq!(bench.row_top(&agent), None);
    bench.click_on_thread(&parent, "thread-expand");
    assert!(bench.row_top(&side).is_some());
    assert!(bench.shows(&format!("side-thread-host-{side}")));
    assert_eq!(bench.row_top(&agent), None);

    bench.click_on_thread(&below, "surface-done");
    assert_eq!(bench.row_top(&below), None);
    assert!(bench.read(|s| s.done_chat_ids.contains(&below)));
    bench.click("threads-filter-done");
    assert!(bench.row_top(&below).is_some());
    assert_eq!(bench.row_top(&parent), None);
    bench.click_on_thread(&below, "surface-more");
    bench.click("threads-menu-reopen");
    assert_eq!(bench.row_top(&below), None);
    bench.click("threads-filter-all");
    assert!(bench.row_top(&below).is_some());
    assert!(bench.row_top(&side).is_some());

    bench.click(format!("thread-row-{side}").leak());
    let place = bench.place().0;
    assert_eq!(place, WorkbenchWindowMode::Agent);
    let active = bench.read(|s| s.active_chat_id.clone());
    assert_eq!(active.as_deref(), Some(&*side));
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
    bench.double_click("surface-done-t-3");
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
    let agent_chosen = "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,
        binding_digest,capabilities_json,state,residency,legacy,revision,projection_revision,
        created_at,updated_at) VALUES('s',?1,'t-2',0,'claude-acp',?2,'{}','created','cold',0,1,1,1,1)";
    let connection = bench.rt.engine().database().write_connection().unwrap();
    connection
        .execute(agent_chosen, (&project_id, "0".repeat(64)))
        .unwrap();
    drop(connection);
    bench.state.update(bench.vcx, |s, _| s.reload_bootstrap());
    bench.open_threads();

    for (end, title) in [("escape", "t 2"), ("enter", "t 2 1 / x")] {
        bench.click_on_thread("t-2", "surface-more");
        bench.click("threads-menu-rename");
        bench.press("end");
        bench.press("space 1 space / space x");
        bench.press(end);
        assert!(!bench.shows("surface-pop-t-2"));
        assert_eq!(bench.listed("t-2").0, title);
    }
    bench.click_on_thread("t-2", "surface-more");
    let to_other: &'static str = format!("threads-move-{other}").leak();
    for deleted in [true, false] {
        bench.state.update(bench.vcx, |s, cx| {
            let project = s.projects.iter_mut().find(|project| project.id == other);
            project.unwrap().worktree_deleted = deleted;
            cx.notify();
        });
        bench.settle();
        if deleted {
            bench.click("threads-menu-move");
        }
        assert_eq!(bench.shows(to_other), !deleted);
    }
    let side_thread = bench.rt.create_side_thread(&project_id, "t-2").unwrap();
    bench.chat_changed(&project_id, "t-2");
    bench.click(to_other);
    assert!(!bench.shows("surface-pop-t-2"));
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

    bench.click(format!("surface-more-{empty}").leak());
    bench.click("pa-rm");
    assert!(bench.page_row_top(&empty).is_some(), "it asks first");
    bench.click("proj-rm-ok");
    assert_eq!(bench.page_row_top(&empty), None);
    assert!(bench.page_row_top(&full).is_some());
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

    bench.press("shift-f10");
    assert!(bench.shows("pa-rm"), "the first project has the menu");
    bench.press("escape");
    bench.click(format!("surface-more-{other}").leak());
    bench.click("pa-rm");
    assert!(bench.shows("proj-rm-ok"));
    bench.right_click(format!("surface-row-{here}").leak());
    bench.right_click(format!("surface-row-{other}").leak());
    assert!(!bench.shows("proj-rm-ok"), "the menu starts over");
}

#[gpui::test]
fn a_changed_thread_of_this_computer_stays_in_its_lane(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 3);
    bench.open_threads();
    bench.click("threads-as-board");
    assert!(bench.shows("lane-Not started"));
    bench.vcx.executor().advance_clock(Duration::from_secs(5));
    let conn = bench.rt.engine().database().write_connection().unwrap();
    conn.execute("UPDATE chats SET updated_at=9 WHERE id='t-2'", ())
        .unwrap();
    drop(conn);
    let changed = BackendEvent::ProjectionChanged {
        project_id,
        chat_id: "t-2".into(),
    };
    (bench.state).update(bench.vcx, |s, cx| s.handle_backend_event(changed, cx));
    while bench.vcx.executor().tick() {
        bench.vcx.update(|w, cx| w.draw(cx).clear(cx));
        assert!(!bench.shows("lane-Not loaded"));
    }
    let first = bench.read(|s| s.thread_list().rows()[0].clone());
    assert_eq!((first.thread.updated_at, first.loaded), (9, true));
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
    assert!(!bench.shows("threads-grouping-By project"));
    bench.click("threads-saved-views");
    bench.press("p / [ 1 space s enter");
    let saved = bench.rt.settings().saved_thread_views().unwrap();
    assert_eq!(
        saved,
        [SavedThreadView {
            name: "p/[1 s".into(),
            status: "All".into(),
            project: None,
            host_filter: None,
            query: "pear".into(),
            layout: "By project".into(),
            has_pull_request: false,
        }]
    );
    bench.press("escape");
    bench.click("threads-as-list");

    bench.press("/");
    bench.press(label("cmd-a", "ctrl-a"));
    bench.press("backspace");
    assert!(bench.row_top("apple-1").is_some());
    bench.click("threads-saved-views");
    bench.click("saved-view-p/[1 s");
    assert!(!bench.shows("thread-card-apple-1"));
    assert!(bench.shows("thread-card-pear-1"));

    bench.click("threads-saved-views");
    bench.click("saved-view-delete-p/[1 s");
    assert!(bench.rt.settings().saved_thread_views().unwrap().is_empty());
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
fn turns_of_hidden_chats_notify(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 2);
    let end_turns = |bench: &mut Bench<'_>, chat_id: &str, turns: std::ops::RangeInclusive<u32>| {
        let conn = bench.rt.engine().database().write_connection().unwrap();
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
    };
    let finish = |bench: &mut Bench<'_>, chat_id: &str, turns: std::ops::RangeInclusive<u32>| {
        end_turns(bench, chat_id, turns);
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

    // Local turn finishing while a remote host is active must still notify once, and a second
    // ProjectionChanged event must not re-notify for the same finished turn.
    let remote =
        sage_host_protocol::id::HostId::Remote(sage_host_protocol::id::HostInstanceId::new());
    bench.state.update(bench.vcx, |s, cx| {
        s.switch_host(remote, cx);
    });
    bench.settle();
    let emit_local_proj = |bench: &mut Bench<'_>| {
        bench.state.update(bench.vcx, |s, cx| {
            s.handle_host_event_envelope(
                sage_host_protocol::event::HostEventEnvelope {
                    host_id: sage_host_protocol::id::HostId::Local,
                    event: sage_host_protocol::event::HostEvent::ProjectionChanged {
                        project_id: project_id.clone(),
                        chat_id: "t-1".into(),
                    },
                },
                cx,
            );
        });
        bench
            .vcx
            .executor()
            .advance_clock(Duration::from_millis(300));
        bench.settle();
    };
    finish(&mut bench, "t-1", 10..=10);
    emit_local_proj(&mut bench);
    assert_eq!(
        notices(&mut bench),
        ["Agent finished a turn in t 1"],
        "background local turn must notify while viewing remote host"
    );
    bench.state.update(bench.vcx, |s, _| {
        s.toasts.clear();
    });
    emit_local_proj(&mut bench);
    assert!(
        notices(&mut bench).is_empty(),
        "second ProjectionChanged must not duplicate finished-turn notice"
    );

    let local = sage_host_protocol::id::HostId::Local;
    for (host, first_turn) in [(local, 11), (remote, 16)] {
        bench
            .state
            .update(bench.vcx, |s, cx| s.switch_host(host, cx));
        bench.settle();
        for steps in 0..5 {
            bench.state.update(bench.vcx, |s, _| s.toasts.clear());
            std::thread::sleep(Duration::from_millis(260));
            let changed = || sage_host_protocol::event::HostEventEnvelope {
                host_id: local,
                event: sage_host_protocol::event::HostEvent::ProjectionChanged {
                    project_id: project_id.clone(),
                    chat_id: "t-2".into(),
                },
            };
            bench.state.update(bench.vcx, |s, cx| {
                s.handle_host_event_envelope(changed(), cx);
            });
            for _ in 0..steps {
                bench.vcx.executor().tick();
            }
            let turn = first_turn + steps;
            end_turns(&mut bench, "t-2", turn..=turn);
            bench.state.update(bench.vcx, |s, cx| {
                s.handle_host_event_envelope(changed(), cx);
            });
            bench.vcx.run_until_parked();
            bench.vcx.executor().advance_clock(Duration::from_secs(1));
            bench.settle();
            assert_eq!(
                notices(&mut bench),
                ["Agent finished a turn in t 2"],
                "turn {turn} ended while the chat list was being read, {steps} steps in"
            );
        }
    }
}

#[gpui::test]
fn agent_lists_only_the_chats_of_the_open_thread(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 5);
    bench
        .rt
        .engine().database()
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
    bench.click("thread-heading");
    assert_eq!(
        bench.read(|s| s.active_chat_id.clone()).as_deref(),
        Some("t-1")
    );
    open(&mut bench, "t-5");
    assert_eq!(shown(&mut bench), [false; 4]);
}

#[gpui::test]
fn open_to_the_side_shows_the_chosen_chat_also_when_only_one_fits(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 2);
    bench.state.update(bench.vcx, |s, cx| {
        s.select_chat("t-1".to_owned(), cx);
    });
    bench.vcx.simulate_resize(size(px(1000.0), px(800.0)));
    bench.open_threads();
    bench.click_on_thread("t-2", "surface-more");
    bench.click("threads-menu-side");
    let active = |bench: &mut Bench<'_>| bench.read(|s| s.active_chat_id.clone());
    assert_eq!(active(&mut bench).as_deref(), Some("t-2"));
    for shown in ["t-1", "t-2"] {
        bench.click("titlebar-other-chat");
        assert_eq!(active(&mut bench).as_deref(), Some(shown));
    }
    bench.vcx.simulate_resize(size(px(1440.0), px(800.0)));
    bench.settle();
    assert!(!bench.shows("titlebar-other-chat"));
}

#[gpui::test]
fn the_tabs_beside_each_chat_come_back_after_a_restart(cx: &mut TestAppContext) {
    use RightPaneLens::{Artifacts, Terminal};
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 2);
    let show = |bench: &mut Bench<'_>, chat: &str| {
        bench.state.update(bench.vcx, |s, cx| {
            s.open_chat_in_agent(&project_id, chat.to_owned(), cx);
        });
        bench.settle();
    };
    for (chat, tabs) in [
        ("t-2", vec![Artifacts]),
        ("t-1", vec![Terminal, Artifacts, Terminal]),
    ] {
        show(&mut bench, chat);
        for tab in tabs {
            bench
                .state
                .update(bench.vcx, |s, cx| s.open_right_pane_lens(tab, cx));
        }
    }
    show(&mut bench, "t-2");
    bench.state.update(bench.vcx, |s, cx| {
        s.open_new_browser_tab(Some("http://127.0.0.1:9/".to_owned()), cx);
        s.open_right_pane_lens(Terminal, cx);
    });
    let with_page = bench.read(|s| s.right_pane_tabs.clone());
    let [Artifacts, page @ RightPaneLens::Browser(_), Terminal] = with_page[..] else {
        panic!("{with_page:?}");
    };
    (bench.state).update(bench.vcx, |s, cx| s.open_right_pane_lens(page, cx));
    bench.vcx.executor().advance_clock(Duration::from_secs(2));
    bench.settle();

    let rt = bench.rt.clone();
    bench.state = bench.vcx.new(|_| WorkbenchState::new(rt));
    let state = bench.state.clone();
    bench.vcx.update(|w, cx| {
        w.replace_root(cx, |w, cx| {
            WorkbenchView::new_with_titlebar(
                state,
                std::rc::Rc::new(sage_gpui_titlebar::render_titlebar),
                w,
                cx,
            )
        });
    });
    bench.settle();
    let tabs =
        |bench: &mut Bench<'_>| bench.read(|s| (s.right_pane_tabs.clone(), s.right_pane_lens));
    show(&mut bench, "t-1");
    assert_eq!(tabs(&mut bench), (vec![Terminal, Artifacts], Terminal));
    show(&mut bench, "t-2");
    assert_eq!(tabs(&mut bench), (with_page, page));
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
    let renamed = bench
        .rt
        .rename_chat(&project_id, &opened[0], "Offline access");
    renamed.unwrap();
    sage_workbench_store::purge_side_chats(bench.rt.engine().database()).unwrap();
    bench.state.update(bench.vcx, |s, _| s.reload_bootstrap());
    bench.chat_changed(&project_id, "t-1");
    assert_eq!(side_threads(&mut bench), opened);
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
            w.replace_root(cx, |w, cx| {
                WorkbenchView::new_with_titlebar(
                    state,
                    std::rc::Rc::new(sage_gpui_titlebar::render_titlebar),
                    w,
                    cx,
                )
            });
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
    let mut bench = open_bench(cx);
    let (rt, project_id) = (bench.rt.clone(), bench.project_id.clone());
    let chats = || {
        rt.engine()
            .database()
            .project_layout(&project_id)
            .unwrap()
            .tabs
            .len()
    };
    let opened = chats();
    let other = bench.base.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let other = bench.rt.create_project(&other).unwrap().project.unwrap();
    bench.rt.switch_project(&bench.project_id).unwrap();
    let connection = bench.rt.engine().database().write_connection().unwrap();
    connection
        .execute_batch(
            "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
               capabilities_json,state,residency,created_at,updated_at)
             SELECT 's-'||id,project_id,id,0,'agent',printf('%064d',0),'{}','ready','cold',1,1
             FROM chats;
             INSERT INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,
               installed_at)
             SELECT project_id,chat_id,id,0,1 FROM agent_sessions;",
        )
        .unwrap();
    drop(connection);
    let unreadable = bench.rt.bootstrap().unwrap_err().to_string();
    assert!(
        unreadable.contains("head metadata is corrupt"),
        "{unreadable}"
    );
    bench
        .rt
        .rename_chat(&bench.project_id, &bench.chat_b, "Kept")
        .unwrap();

    bench.state.update(bench.vcx, |state, _| {
        (state.active_project, state.active_chat_id) = (None, None);
        state.projects.clear();
        state.reload_bootstrap();
        state.window_mode = WorkbenchWindowMode::Surface;
    });
    bench.settle();
    bench.click("surface-rail-projects");
    assert!(bench.vcx.debug_bounds("surface-projects-error").is_some());
    bench.click(format!("surface-row-{}", other.id).leak());
    let in_other = |s: &WorkbenchState| {
        let open = s.active_project.as_ref().map(|open| open.id.clone());
        (s.bootstrap_error.clone(), open)
    };
    assert_eq!(bench.read(in_other), (None, Some(other.id.clone())));
    assert_eq!(chats(), opened);

    bench.rt.switch_project(&bench.project_id).unwrap_err();
    let reopened = bench.rt.bootstrap().unwrap().project.unwrap();
    assert_eq!(reopened.id, other.id);
}

#[gpui::test]
fn archive_undo_restore_and_delete_take_the_whole_thread(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 3);
    let create = || bench.rt.create_side_thread(&project_id, "t-1").unwrap();
    let [kept, archived_before] = [create(), create()];
    let connection = bench.rt.engine().database().write_connection().unwrap();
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
        bench.click_on_thread("t-1", "surface-more");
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
            .map(|id| sage_acp_store::chat_exists(bench.rt.engine().database(), id).unwrap())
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
    assert!(left(&bench)[0], "it asks first");
    bench.click("page-search");
    bench.vcx.simulate_input("x");
    bench.press("backspace");
    assert!(!bench.shows("archive-delete-t-1-ok"), "it must ask again");
    bench.click("surface-delete-t-1");
    bench.click("archive-delete-t-1-ok");
    assert_eq!(left(&bench), [false, false, false, true, true]);
    assert_eq!(bench.read(draft), None);
}

#[gpui::test]
fn the_only_thread_of_a_project_is_archived_and_brought_back(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project_id = bench.project_id.clone();
    bench.seed_chats(&project_id, "t", 1);
    for chat in [bench.chat_a.clone(), bench.chat_b.clone()] {
        bench.rt.archive_chat(&project_id, &chat).unwrap();
    }
    bench.open_threads();
    bench.click_on_thread("t-1", "surface-more");
    bench.click("threads-menu-archive");
    bench.press(label("cmd-2", "ctrl-2"));
    let shown = |s: &WorkbenchState| {
        let project = s.active_project.as_ref().map(|project| project.id.clone());
        (project, s.active_chat_id.clone())
    };
    assert_eq!(bench.read(shown), (Some(project_id.clone()), None));

    bench
        .state
        .update(bench.vcx, |s, cx| s.restore_last_archived(cx));
    bench.chat_changed(&project_id, "t-1");
    assert_eq!(bench.listed("t-1").1, project_id);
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
fn typing_works_right_after_a_start_on_now(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let project = bench.project_id.clone();
    bench.seed_chats(&project, "t", 2);
    let rt = bench.rt.clone();
    bench.vcx.update(|window, cx| {
        let state = cx.new(|cx| {
            let mut state = WorkbenchState::new(rt);
            state.set_window_mode(WorkbenchWindowMode::Surface, cx);
            state
        });
        bench.state = state.clone();
        window.replace_root(cx, |window, cx| {
            WorkbenchView::new_with_titlebar(
                state,
                std::rc::Rc::new(sage_gpui_titlebar::render_titlebar),
                window,
                cx,
            )
        });
    });
    bench.settle();
    bench.vcx.simulate_input("a");
    bench.settle();
    let draft = bench.read(|s| s.composer_drafts.get("__new_thread__").cloned());
    assert_eq!(draft.as_deref(), Some("a"));
}

#[gpui::test]
fn a_terminal_opened_from_new_tab_has_the_keyboard(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    bench.state.update(bench.vcx, |state, cx| {
        state.open_right_pane_lens(RightPaneLens::Files, cx);
    });
    bench.settle();
    bench.click("rp-tab-new");
    bench.tab_and_press_enter(1);
    assert_eq!(bench.read(|s| s.right_pane_lens), RightPaneLens::Terminal);
    let places = bench.vcx.update(|window, _| window.context_stack());
    assert!(places.iter().any(|place| place.contains("Terminal")));
}

#[gpui::test]
fn recent_pages_are_reached_by_arrow_keys_and_open_on_a_slow_click(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    for page in 0..6 {
        let url = format!("http://127.0.0.1:9/{page}");
        assert!((bench.rt.browsing_history()).record_visit(&url, &url, Some("A page")));
    }
    bench.vcx.update(|window, _| window.activate_window());
    bench.vcx.simulate_resize(size(px(1440.0), px(420.0)));
    bench.state.update(bench.vcx, |state, cx| {
        state.open_right_pane_lens(RightPaneLens::NewTab, cx);
    });
    bench.settle();
    bench.click("rp-nt-search-box");
    let last = "rp-nt-web-hit-5";
    let bottom = |bench: &mut Bench<'_>| bench.vcx.debug_bounds(last).unwrap().bottom();
    assert!(bottom(&mut bench) > px(420.0));
    for _ in 0..6 {
        bench.press("down");
    }
    assert!(bottom(&mut bench) <= px(420.0));

    let place = bench.vcx.debug_bounds(last).unwrap().center();
    let (left, none) = (MouseButton::Left, Modifiers::default());
    bench.vcx.simulate_mouse_down(place, left, none);
    bench.settle();
    bench.vcx.simulate_mouse_up(place, left, none);
    bench.settle();
    let shown = bench.read(|s| s.right_pane_lens);
    assert!(matches!(shown, RightPaneLens::Browser(_)), "{shown:?}");
}

#[gpui::test]
fn the_right_pane_keeps_the_keyboard_until_its_last_tab_closes(cx: &mut TestAppContext) {
    let mut bench = open_bench(cx);
    let chat = bench.chat_a.clone();
    // New tab tiles order after search box: 1=Terminal, 2=Browser, 3=Artifacts.
    for (steps, expects_browser) in [(2, true), (3, false)] {
        bench.state.update(bench.vcx, |state, cx| {
            state.open_right_pane_lens(RightPaneLens::NewTab, cx);
        });
        bench.settle();
        bench.click("rp-nt-search-box");
        bench.tab_and_press_enter(steps);
        let lens = bench.read(|s| s.right_pane_lens);
        if expects_browser {
            assert!(
                matches!(lens, RightPaneLens::Browser(_)),
                "unexpected {lens:?}"
            );
        } else {
            assert_eq!(lens, RightPaneLens::Artifacts);
        }
    }
    bench.tab_and_press_enter(1);
    assert!(matches!(
        bench.read(|s| s.right_pane_lens),
        RightPaneLens::Browser(_)
    ));
    bench.tab_and_press_enter(1);
    assert!(!bench.read(|s| s.right_pane_open));
    bench.vcx.simulate_input("a");
    bench.settle();
    let draft = bench.read(|s| s.composer_drafts.get(&chat).cloned());
    assert_eq!(draft.as_deref(), Some("a"), "the message box is next");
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

#[gpui::test]
fn titlebar_places_mode_pill_left_settings_right_and_search_remembers_five_queries(
    cx: &mut TestAppContext,
) {
    use sage_gpui_core::state::ActiveOverlay;

    let mut bench = open_bench(cx);
    // First-page Surface wordmark must fit unclipped at narrow 900px width.
    bench.click("mode-toggle-surface");
    bench.vcx.simulate_resize(size(px(900.0), px(800.0)));
    bench.settle();
    assert!(bench.shows("now-welcome"));
    let first_left = bench.vcx.debug_bounds("titlebar-left").unwrap();
    let wordmark = bench.vcx.debug_bounds("titlebar-wordmark").unwrap();
    assert!(
        wordmark.right() <= first_left.right(),
        "First-page Sage wordmark must fit unclipped at 900px: {wordmark:?} vs left {first_left:?}"
    );
    bench.click("mode-toggle-agent");
    bench.vcx.simulate_resize(size(px(1440.0), px(900.0)));
    bench.settle();

    let sidebar = bench.vcx.debug_bounds("titlebar-toggle-sidebar").unwrap();
    let surface = bench.vcx.debug_bounds("mode-toggle-surface").unwrap();
    let editor = bench.vcx.debug_bounds("mode-toggle-editor").unwrap();
    let back = bench.vcx.debug_bounds("titlebar-nav-back").unwrap();
    let right_pane = bench.vcx.debug_bounds("titlebar-right-pane").unwrap();
    let settings = bench.vcx.debug_bounds("titlebar-settings").unwrap();
    assert!(sidebar.right() <= surface.left());
    assert!(editor.right() <= back.left());
    assert!(right_pane.right() <= settings.left());

    // Settings gear opens Surface Settings from both Agent and Editor.
    bench.click("titlebar-settings");
    assert_eq!(
        bench.read(|s| (s.window_mode, s.surface_page)),
        (WorkbenchWindowMode::Surface, SurfacePage::Settings)
    );
    bench.click("mode-toggle-editor");
    bench.vcx.simulate_resize(size(px(1240.0), px(800.0)));
    bench.settle();
    let notch = bench.vcx.debug_bounds("notch").unwrap();
    let left_box = bench.vcx.debug_bounds("titlebar-left").unwrap();
    let ed_fwd = bench.vcx.debug_bounds("titlebar-nav-forward").unwrap();
    assert!(
        ed_fwd.right() <= notch.left() && ed_fwd.right() <= left_box.right(),
        "Editor menus and Back/Forward must fit unclipped inside left titlebar at 1240px: {ed_fwd:?} vs left {left_box:?} notch {notch:?}"
    );
    for anchor in [
        sage_gpui_core::walkthrough::WalkthroughAnchor::LevelSwitch,
        sage_gpui_core::walkthrough::WalkthroughAnchor::Settings,
    ] {
        let tracked = bench
            .vcx
            .read(|cx| sage_gpui_core::walkthrough::walkthrough_anchor_bounds(anchor, cx));
        assert!(
            tracked.is_some_and(|b| f32::from(b.size.width) >= 24.0),
            "TitleBar anchor {anchor:?} must report live painted bounds"
        );
    }
    bench.click("titlebar-settings");
    assert_eq!(
        bench.read(|s| (s.window_mode, s.surface_page)),
        (WorkbenchWindowMode::Surface, SurfacePage::Settings)
    );

    bench.click("mode-toggle-agent");
    bench.vcx.simulate_resize(size(px(900.0), px(800.0)));
    bench.click("titlebar-toggle-sidebar");
    let notch_900 = bench.vcx.debug_bounds("notch").unwrap();
    let fwd_900 = bench.vcx.debug_bounds("titlebar-nav-forward").unwrap();
    let new_thread_900 = bench.vcx.debug_bounds("titlebar-new-thread").unwrap();
    assert!(!bench.shows("titlebar-chat-search"));
    assert!(!bench.shows("titlebar-new-chat"));
    assert!(
        fwd_900.right() <= notch_900.left(),
        "Pinned Agent controls must clear notch at 900px: {fwd_900:?} vs {notch_900:?}"
    );
    assert!(
        notch_900.right() <= new_thread_900.left(),
        "Top-right New thread must clear notch at 900px: {notch_900:?} vs {new_thread_900:?}"
    );

    let long_query = "x".repeat(150);
    let long_capped = "x".repeat(128);
    for q in [
        "alpha",
        "beta",
        "gamma",
        "delta",
        "epsilon",
        "Beta",
        long_query.as_str(),
    ] {
        bench.state.update(bench.vcx, |s, cx| {
            s.show_overlay(ActiveOverlay::ChatSearch, cx);
        });
        bench.settle();
        bench.vcx.simulate_input(q);
        bench.settle();
        bench.press("enter");
        bench.state.update(bench.vcx, |s, cx| {
            s.overlay = None;
            cx.notify();
        });
        bench.settle();
    }
    bench.state.update(bench.vcx, |s, cx| {
        s.show_overlay(ActiveOverlay::ChatSearch, cx);
    });
    bench.settle();
    bench.vcx.executor().advance_clock(Duration::from_secs(1));
    bench.settle();
    assert!(bench.shows("quick-open-recent-searches"));
    assert!(bench.shows("quick-open-recent-search-0"));
    assert!(bench.shows("quick-open-recent-search-4"));
    assert!(!bench.shows("quick-open-recent-search-5"));
    let saved_path = bench.rt.profile_dir().join("recent-searches.json");
    let expected = vec![
        long_capped,
        "Beta".to_owned(),
        "epsilon".to_owned(),
        "delta".to_owned(),
        "gamma".to_owned(),
    ];
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let mut saved: Vec<String> = Vec::new();
    while std::time::Instant::now() < deadline {
        if let Ok(raw) = std::fs::read_to_string(&saved_path)
            && let Ok(parsed) = serde_json::from_str::<Vec<String>>(&raw)
        {
            saved = parsed;
            if saved == expected {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(saved, expected);

    bench.click("quick-open-recent-search-0");
    assert_eq!(bench.read(|s| s.overlay), Some(ActiveOverlay::ChatSearch));
    assert!(!bench.shows("quick-open-recent-searches"));

    bench.state.update(bench.vcx, |s, cx| {
        s.overlay = None;
        cx.notify();
    });
    bench.settle();
    bench.state.update(bench.vcx, |s, cx| {
        s.show_overlay(ActiveOverlay::ChatSearch, cx);
    });
    bench.settle();
    bench.vcx.executor().advance_clock(Duration::from_secs(1));
    bench.settle();
    bench.click("quick-open-recent-searches-clear");
    assert_eq!(bench.read(|s| s.overlay), Some(ActiveOverlay::ChatSearch));
    assert!(!bench.shows("quick-open-recent-searches"));
}
