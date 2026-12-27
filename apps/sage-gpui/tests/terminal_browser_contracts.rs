use std::cell::Cell;
use std::net::TcpListener;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AppContext as _, ClipboardItem, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, Keystroke, Modifiers, ParentElement as _, Render, Styled as _, TestAppContext,
    VisualTestContext, Window, div,
};
use gpui_component::Root;
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui::agent::AgentView;
use sage_gpui::browser::{BrowserTabState, detect_local_dev_servers};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::{CloseEditorTab, register_keybindings};
use sage_gpui::state::{RightPaneLens, WorkbenchState};
use sage_gpui::terminal::{
    MAX_TERMINALS_PER_PROJECT, TerminalCapacityError, TerminalDock, TerminalProjectAuthority,
    TerminalTabRegistry,
};
use sage_terminal::TerminalError;
use sage_test_support::TestTempDir;

mod editor_steps;
use editor_steps::{click, settle, wait_until};

#[test]
fn shells_run_on_in_their_project_until_it_is_removed() {
    let access = TerminalProjectAuthority::new(Some("a"));
    let mut shells = TerminalTabRegistry::default();
    let in_a = access.current_scope().unwrap();
    for _ in 0..MAX_TERMINALS_PER_PROJECT {
        let shell = shells.begin_spawn(&in_a, None).unwrap();
        shells.complete_spawn(shell, &in_a, &access);
    }
    let one_more = shells.begin_spawn(&in_a, None);
    assert_eq!(one_more, Err(TerminalCapacityError::PerProjectLimit));

    access.sync_project(Some("b")).unwrap();
    let in_b = access.current_scope().unwrap();
    assert_eq!(shells.project_count("b"), 0);
    let shell = shells.begin_spawn(&in_b, None).unwrap();
    shells.complete_spawn(shell, &in_b, &access);
    access.sync_project(None).unwrap();
    for scope in [&in_a, &in_b] {
        let allowed = access.authorize(&scope.project, scope.generation);
        assert!(allowed.is_ok(), "{scope:?}");
    }
    let back_in_a = access.sync_project(Some("a")).unwrap();
    assert_eq!(back_in_a, in_a);

    access.sync_project(Some("b")).unwrap();
    access.reconcile_live_projects(&["b".to_owned()]);
    let ended = shells.reap_project("a");
    assert_eq!(ended.len(), MAX_TERMINALS_PER_PROJECT);
    let refused = access.authorize(&in_a.project, in_a.generation);
    assert_eq!(refused, Err(TerminalError::InvalidScope));
    assert!(access.authorize(&in_b.project, in_b.generation).is_ok());
    assert_eq!(shells.project_count("b"), 1);
}

#[test]
fn a_shell_that_starts_too_late_is_ended_and_else_joins_its_own_project() {
    let access = TerminalProjectAuthority::new(Some("a"));
    let mut shells = TerminalTabRegistry::default();
    let scope = access.current_scope().unwrap();

    let closed = shells.begin_spawn(&scope, None).unwrap();
    shells.close_tab(closed);
    let outcome = shells.complete_spawn(closed, &scope, &access);
    assert_eq!(outcome, None, "tab closed");

    let command = Some("npm run dev".to_owned());
    let hidden = shells.begin_spawn(&scope, command.clone()).unwrap();
    access.sync_project(Some("b")).unwrap();
    let joined = shells.complete_spawn(hidden, &scope, &access).unwrap();
    assert_eq!((joined.tab_id, joined.project_id.as_str()), (hidden, "a"));
    assert_eq!(joined.queued_command, command);
    assert_eq!(shells.active_tab_id("b"), None);

    let stale = shells.begin_spawn(&scope, None).unwrap();
    access.reload_project("a");
    let outcome = shells.complete_spawn(stale, &scope, &access);
    assert_eq!(outcome, None, "project reloaded");
    assert_eq!(shells.project_count("a"), 1);
}

struct TerminalInApp {
    terminal: Entity<TerminalDock>,
    focus: FocusHandle,
    closed_tabs: Rc<Cell<u32>>,
}

impl Render for TerminalInApp {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let closed = Rc::clone(&self.closed_tabs);
        div()
            .key_context("Workbench")
            .track_focus(&self.focus)
            .size_full()
            .on_action(move |_: &CloseEditorTab, _, _| closed.set(closed.get() + 1))
            .child(self.terminal.clone())
    }
}

struct Shells {
    runtime: BackendRuntime,
    state: Entity<WorkbenchState>,
    app_focus: FocusHandle,
    closed_tabs: Rc<Cell<u32>>,
    folder: TestTempDir,
}

impl Drop for Shells {
    fn drop(&mut self) {
        let _ = self.runtime.engine().terminals().shutdown();
    }
}

impl Shells {
    fn open(cx: &mut TestAppContext) -> (Self, VisualTestContext) {
        cx.background_executor.allow_parking();
        cx.update(gpui_component::init);
        cx.update(register_keybindings);
        let folder = TestTempDir::new("sage-shells");
        let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
        let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
        let app_focus = cx.update(|cx| cx.focus_handle());
        let closed_tabs = Rc::new(Cell::new(0));
        let window = cx.add_window(|window, cx| {
            let terminal = cx.new(|cx| TerminalDock::new(state.clone(), window, cx));
            let app = cx.new(|_| TerminalInApp {
                terminal,
                focus: app_focus.clone(),
                closed_tabs: Rc::clone(&closed_tabs),
            });
            Root::new(app, window, cx)
        });
        let shells = Self {
            runtime,
            state,
            app_focus,
            closed_tabs,
            folder,
        };
        (shells, VisualTestContext::from_window(window.into(), cx))
    }

    fn change(&self, vcx: &mut VisualTestContext, change: impl FnOnce(&mut WorkbenchState)) {
        self.state.update(vcx, |s, cx| {
            change(s);
            cx.notify();
        });
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    }

    fn open_project(&self, vcx: &mut VisualTestContext, name: &str) {
        let repo = self.folder.join(name);
        std::fs::create_dir(&repo).unwrap();
        let created = self.runtime.create_project(&repo).unwrap();
        self.change(vcx, |s| {
            s.projects = created.projects;
            s.active_project = created.project;
        });
    }

    fn running(&self) -> usize {
        self.runtime
            .engine()
            .terminals()
            .active_session_count()
            .unwrap()
    }

    fn reopen(&self, vcx: &mut VisualTestContext) {
        self.change(vcx, |s| s.terminal_open = false);
        vcx.update(|window, cx| window.blur(cx));
        self.change(vcx, |s| s.terminal_open = true);
        settle(vcx);
    }
}

fn nothing_has_the_keyboard(vcx: &mut VisualTestContext) -> bool {
    vcx.update(|window, cx| window.focused(cx).is_none())
}

fn commit_text(vcx: &mut VisualTestContext, text: &str) {
    let keystroke = Keystroke {
        modifiers: Modifiers::none(),
        key: String::new(),
        key_char: Some(text.into()),
    };
    assert!(vcx.update(|window, cx| window.dispatch_keystroke(keystroke, cx)));
}

fn type_from_an_input_method(vcx: &mut VisualTestContext, text: &str) {
    commit_text(vcx, text);
    vcx.simulate_keystrokes("enter");
}

#[gpui::test]
fn only_a_running_shell_takes_the_keyboard_and_a_closed_one_stays_closed(cx: &mut TestAppContext) {
    let (shells, vcx) = &mut Shells::open(cx);
    shells.change(vcx, |s| {
        s.window_mode = WorkbenchWindowMode::Agent;
        s.right_pane_open = true;
        s.right_pane_lens = RightPaneLens::Terminal;
    });
    settle(vcx);
    assert_eq!(shells.running(), 0, "no project is open");
    shells.open_project(vcx, "first");
    wait_until(vcx, "a shell", |_| shells.running() == 1);
    assert!(nothing_has_the_keyboard(vcx));

    shells.change(vcx, |s| s.window_mode = WorkbenchWindowMode::Editor);
    shells.reopen(vcx);
    wait_until(vcx, "the tab", |vcx| {
        vcx.debug_bounds("term-tab-close-1").is_some()
    });
    shells.reopen(vcx);
    assert!(!nothing_has_the_keyboard(vcx));
    let written = "ok नमस्ते 🚀";
    let command = if cfg!(windows) {
        format!("[IO.File]::WriteAllText((Join-Path $PWD typed.txt),'{written}')")
    } else {
        format!("printf '%s' '{written}' > typed.txt")
    };
    type_from_an_input_method(vcx, &command);
    let typed = shells.folder.join("first").join("typed.txt");
    wait_until(vcx, "the typed command", |_| {
        std::fs::read_to_string(&typed).is_ok_and(|text| text == written)
    });

    click(vcx, "term-tab-close-1");
    wait_until(vcx, "the shell is closed", |_| shells.running() == 0);
    shells.reopen(vcx);
    assert!(vcx.debug_bounds("term-empty-state").is_some());
    assert_eq!(shells.running(), 0);
    assert!(nothing_has_the_keyboard(vcx));

    shells.open_project(vcx, "second");
    wait_until(vcx, "the second shell", |vcx| {
        vcx.debug_bounds("term-tab-close-2").is_some()
    });
    shells.reopen(vcx);
    type_from_an_input_method(vcx, "exit");
    wait_until(vcx, "the shell ended", |vcx| {
        vcx.debug_bounds("term-process-exited").is_some()
    });
    shells.reopen(vcx);
    assert!(nothing_has_the_keyboard(vcx), "a shell that ended");
}

#[gpui::test]
fn text_typed_while_a_shell_starts_reaches_only_that_shell(cx: &mut TestAppContext) {
    let (shells, vcx) = &mut Shells::open(cx);
    shells.change(vcx, |s| {
        s.window_mode = WorkbenchWindowMode::Editor;
        s.terminal_open = false;
    });
    shells.open_project(vcx, "first");
    shells.change(vcx, |s| s.terminal_open = true);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("term-starting-state").is_some());
    commit_text(vcx, "mkdir for-");
    vcx.write_to_clipboard(ClipboardItem::new_string("fir".into()));
    vcx.simulate_keystrokes("ctrl-shift-v");
    commit_text(vcx, "st\n");
    shells.open_project(vcx, "second");
    assert!(vcx.debug_bounds("term-starting-state").is_some());
    commit_text(vcx, "mkdir for-second\n");
    let made = |project: &str, name: &str| shells.folder.join(project).join(name).exists();
    wait_until(vcx, "both commands", |_| {
        made("first", "for-first") && made("second", "for-second")
    });
    assert!(!made("first", "for-second") && !made("second", "for-first"));
}

#[cfg(not(windows))]
#[gpui::test]
fn a_long_text_reaches_a_program_whole(cx: &mut TestAppContext) {
    let (shells, vcx) = &mut Shells::open(cx);
    shells.change(vcx, |s| s.window_mode = WorkbenchWindowMode::Editor);
    shells.open_project(vcx, "long");
    shells.reopen(vcx);
    wait_until(vcx, "the shell", |vcx| {
        shells.running() == 1 && vcx.debug_bounds("term-starting-state").is_none()
    });
    commit_text(vcx, "cat > got.txt\n");
    let got = shells.folder.join("long").join("got.txt");
    wait_until(vcx, "the program", |_| got.exists());
    let long: String = (0..9000)
        .map(|line| format!("line {line} \u{e9}\n"))
        .collect();
    commit_text(vcx, &long);
    vcx.simulate_keystrokes("ctrl-d");
    wait_until(vcx, "the whole text", |_| {
        std::fs::read_to_string(&got).is_ok_and(|text| text == long)
    });
}

#[cfg(unix)]
#[gpui::test]
fn ctrl_c_stops_a_program_that_leaves_a_long_text_unread(cx: &mut TestAppContext) {
    let (shells, vcx) = &mut Shells::open(cx);
    shells.change(vcx, |s| s.window_mode = WorkbenchWindowMode::Editor);
    shells.open_project(vcx, "unread");
    shells.reopen(vcx);
    wait_until(vcx, "the shell", |vcx| {
        shells.running() == 1 && vcx.debug_bounds("term-starting-state").is_none()
    });
    let folder = shells.folder.join("unread");
    commit_text(vcx, "touch started.txt; sleep 300\n");
    wait_until(vcx, "the program", |_| folder.join("started.txt").exists());
    commit_text(vcx, &"touch pasted.txt\n".repeat(20_000));
    commit_text(vcx, "touch typed.txt\n");
    vcx.simulate_keystrokes("ctrl-c");
    commit_text(vcx, "touch after.txt\n");
    wait_until(vcx, "the next command", |_| {
        folder.join("after.txt").exists()
    });
    assert!(!folder.join("pasted.txt").exists());
    assert!(!folder.join("typed.txt").exists());
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_w_closes_a_tab_only_outside_the_terminal(cx: &mut TestAppContext) {
    let (shells, vcx) = &mut Shells::open(cx);
    shells.change(vcx, |s| {
        s.window_mode = WorkbenchWindowMode::Editor;
        s.terminal_open = false;
    });
    let focus_app = |vcx: &mut VisualTestContext| {
        vcx.update(|window, cx| shells.app_focus.focus(window, cx));
    };
    let app_has_the_keyboard = |vcx: &mut VisualTestContext| {
        vcx.update(|window, cx| window.focused(cx).as_ref() == Some(&shells.app_focus))
    };
    focus_app(vcx);
    vcx.simulate_keystrokes("ctrl-w");
    assert_eq!(shells.closed_tabs.get(), 1);

    for (project, running, is_reopened) in [("first", 1, false), ("second", 2, true)] {
        shells.change(vcx, |s| s.terminal_open = false);
        shells.open_project(vcx, project);
        shells.change(vcx, |s| s.terminal_open = true);
        if is_reopened {
            shells.change(vcx, |s| s.terminal_open = false);
            shells.change(vcx, |s| s.terminal_open = true);
        }
        assert!(!app_has_the_keyboard(vcx), "{project}: the shell starts");
        focus_app(vcx);
        wait_until(vcx, "the shell", |vcx| {
            shells.running() == running && vcx.debug_bounds("term-starting-state").is_none()
        });
        assert!(app_has_the_keyboard(vcx), "{project}: the shell is ready");
    }
    shells.change(vcx, |s| s.terminal_open = false);
    shells.change(vcx, |s| s.terminal_open = true);
    assert!(!app_has_the_keyboard(vcx));
    vcx.simulate_keystrokes("ctrl-w");
    assert_eq!(shells.closed_tabs.get(), 1);
}

#[gpui::test]
fn browser_tabs_sleep_when_hidden_wake_on_a_click_and_close_alone(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let profile = TestTempDir::new("sage-browser-tabs");
    let runtime = BackendRuntime::open_in(profile.to_owned()).unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime));
    state.update(cx, |s, _| {
        s.window_mode = WorkbenchWindowMode::Agent;
        s.right_pane_open = true;
        s.right_pane_lens = RightPaneLens::NewTab;
    });
    let window = cx.add_window(|window, cx| {
        let terminal = cx.new(|cx| TerminalDock::new(state.clone(), window, cx));
        let agent = cx.new(|cx| AgentView::new(state.clone(), terminal, window, cx));
        Root::new(agent, window, cx)
    });
    let vcx = &mut VisualTestContext::from_window(window.into(), cx);
    settle(vcx);
    click(vcx, "rp-nt-browser");
    click(vcx, "rp-tab-new");
    click(vcx, "rp-nt-browser");
    let tabs = |vcx: &mut VisualTestContext| {
        state.read_with(vcx, |s, _| {
            let tabs = s
                .browser_tabs
                .iter()
                .map(|tab| (tab.id, tab.lifecycle_state));
            (s.right_pane_lens, tabs.collect::<Vec<_>>())
        })
    };
    let (first, second) = (RightPaneLens::Browser(1), RightPaneLens::Browser(2));
    let (awake, frozen) = (BrowserTabState::Awake, BrowserTabState::Frozen);
    assert_eq!(tabs(vcx).0, second);
    vcx.background_executor
        .advance_clock(Duration::from_secs(3));
    settle(vcx);
    assert_eq!(tabs(vcx), (second, vec![(1, frozen), (2, awake)]));
    click(vcx, "rp-tab-browser-1");
    assert_eq!(tabs(vcx), (first, vec![(1, awake), (2, awake)]));
    click(vcx, "rp-tab-browser-1-x");
    assert_eq!(tabs(vcx), (second, vec![(2, awake)]));
}

#[test]
fn a_local_server_is_found_on_both_kinds_of_loopback_address() {
    let port_of = |listener: &TcpListener| listener.local_addr().unwrap().port();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let closed = port_of(&TcpListener::bind("127.0.0.1:0").unwrap());
    let open = port_of(&server);
    assert_eq!(detect_local_dev_servers(&[open, closed]), [open]);
    if let Ok(server) = TcpListener::bind("[::1]:0") {
        let open = port_of(&server);
        assert_eq!(detect_local_dev_servers(&[open]), [open]);
    }
}
