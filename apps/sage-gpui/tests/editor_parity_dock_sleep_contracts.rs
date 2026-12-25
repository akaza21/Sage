//! PR-08 Editor contracts on real `BackendRuntime` projects and real shells:
//! 1. Leaving Editor retires an idle Editor-spawned dock shell and returning wakes one; a shell
//!    with user input and an Agent right-pane shell both survive the round trip.
//! 2. The Explorer reveals the active Diff resource; an Outline jump from it opens the File tab.

use std::fs;
use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, KeyUpEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    TestAppContext, VisualTestContext,
};
use gpui_component::input::{Copy, SelectAll};
use sage_domain::chat::WorkbenchWindowMode::{Agent, Editor};
use sage_domain::resource::ResourceRef;
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{ActiveOverlay, PendingTerminalCommand, RightPaneLens, WorkbenchState};
use sage_gpui::terminal::{OutputCommand, TerminalCommand, TerminalDock};

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..4 {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    }
}

fn runtime(cx: &mut TestAppContext, tag: &str) -> (std::path::PathBuf, BackendRuntime) {
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let base = std::env::temp_dir().join(format!("sage-pr08-{tag}-{}", uuid::Uuid::new_v4()));
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    (base, rt)
}

#[gpui::test]
fn editor_dock_sleeps_idle_shells_and_keeps_used_and_agent_shells(cx: &mut TestAppContext) {
    let (base, rt) = runtime(cx, "dock");
    let [a, b] = ["a", "b"].map(|d| {
        fs::create_dir_all(base.join(d)).unwrap();
        rt.create_project(&base.join(d)).unwrap().project.unwrap()
    });
    let projects = rt.bootstrap().unwrap().projects;
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        (s.projects, s.active_project, s.window_mode) = (projects, Some(a.clone()), Editor);
        s.terminal_open = true;
        s
    });
    let window = cx.add_window(|w, cx| {
        let dock = cx.new(|cx| TerminalDock::new(state.clone(), w, cx));
        gpui_component::Root::new(dock, w, cx)
    });
    let vcx = &mut VisualTestContext::from_window(window.into(), cx);
    let step = |vcx: &mut VisualTestContext, m: Option<_>, want: usize, why: &str| {
        if let Some(m) = m {
            state.update(vcx, |s, cx| s.set_window_mode(m, cx));
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while rt.terminals().active_session_count().unwrap() != want {
            assert!(Instant::now() < deadline, "{why}: expected {want} shells");
            settle(vcx);
            std::thread::sleep(Duration::from_millis(25));
        }
        settle(vcx);
    };
    step(vcx, None, 1, "editor auto-starts a shell");
    step(vcx, Some(Agent), 0, "idle editor shell sleeps on leave");
    step(vcx, Some(Editor), 1, "returning to editor wakes a shell");
    state.update(vcx, |s, cx| {
        let (command, hint) = ("echo kept".into(), "".into());
        s.pending_terminal_command = Some(PendingTerminalCommand { command, hint });
        cx.notify();
    });
    step(vcx, Some(Agent), 1, "a used shell survives leaving editor");
    state.update(vcx, |s, cx| {
        (s.active_project, s.right_pane_open) = (Some(b), true);
        s.open_right_pane_lens(RightPaneLens::Terminal, cx);
    });
    step(vcx, None, 2, "agent right pane spawns its own shell");
    state.update(vcx, |s, cx| {
        s.close_right_pane_tab(RightPaneLens::Terminal, cx)
    });
    step(vcx, Some(Editor), 2, "editor reuses the agent shell");
    step(
        vcx,
        Some(Agent),
        2,
        "agent shell outlives an editor round trip",
    );
    state.update(vcx, |s, cx| s.set_window_mode(Editor, cx));
    settle(vcx);
    let new = vcx.debug_bounds("term-new-session").unwrap();
    vcx.simulate_click(new.center(), Modifiers::default());
    step(vcx, None, 3, "a second shell in the project");
    state.update(vcx, |s, cx| {
        s.active_project = Some(a);
        cx.notify();
    });
    settle(vcx);
    let menu = vcx.debug_bounds("term-other-projects-btn").unwrap();
    vcx.simulate_click(menu.center(), Modifiers::default());
    vcx.simulate_keystrokes("down enter");
    vcx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("enter").unwrap(),
    });
    settle(vcx);
    step(vcx, None, 2, "the menu's first key press closes one shell");
    let _ = rt.terminals().shutdown();
    let _ = fs::remove_dir_all(&base);
}

#[gpui::test]
fn explorer_follows_active_diff_and_outline_jump_from_diff_opens_file(cx: &mut TestAppContext) {
    let (base, rt) = runtime(cx, "editor");
    fs::create_dir_all(base.join("repo/src/nested")).unwrap();
    fs::write(
        base.join("repo/src/nested/deep.rs"),
        "fn a() {}\nfn b() {}\n",
    )
    .unwrap();
    let proj = rt
        .create_project(&base.join("repo"))
        .unwrap()
        .project
        .unwrap();
    let (pid, root) = (proj.id.clone(), proj.roots[0].id.clone());
    let path = "src/nested/deep.rs".to_owned();
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt);
        (s.active_project, s.window_mode, s.sidebar_collapsed) = (Some(proj), Editor, false);
        s
    });
    let st = state.clone();
    let (_, vcx) = cx.add_window_view(move |w, cx| WorkbenchView::new(st, w, cx));
    vcx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
    let (root_id, relative_path) = (root.clone(), path.clone());
    let res = ResourceRef {
        root_id,
        relative_path,
    };
    state.update(vcx, |s, cx| s.open_diff_tab(res, cx));
    settle(vcx);
    let row = vcx.debug_bounds("explorer-entry-src/nested/deep.rs");
    assert!(row.is_some(), "explorer reveals the active diff's folder");

    let outline = vcx.debug_bounds("rail-pane-outline").expect("outline pane");
    vcx.simulate_click(outline.center(), Modifiers::default());
    settle(vcx);
    let sym = vcx
        .debug_bounds("outline-sym-L2")
        .expect("outline lists fn b");
    vcx.simulate_click(sym.center(), Modifiers::default());
    settle(vcx);
    state.read_with(vcx, |s, _| {
        let file_tab = format!("file:{pid}:{root}:{path}");
        assert_eq!(s.active_editor_tab_id, Some(file_tab));
        assert!(
            s.editor_pending_line.is_none(),
            "File tab consumed the jump line"
        );
    });
    let _ = fs::remove_dir_all(&base);
}

#[gpui::test]
fn panel_fills_the_center_until_a_file_opens_and_its_edge_resizes_it(cx: &mut TestAppContext) {
    let (base, rt) = runtime(cx, "editor-panel");
    fs::create_dir_all(base.join("repo")).unwrap();
    fs::write(base.join("repo/a.rs"), "fn a() {}\n").unwrap();
    let proj = rt
        .create_project(&base.join("repo"))
        .unwrap()
        .project
        .unwrap();
    let root_id = proj.roots[0].id.clone();
    let file = ResourceRef {
        root_id,
        relative_path: "a.rs".into(),
    };
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        (s.active_project, s.window_mode, s.terminal_open) = (Some(proj), Editor, true);
        s
    });
    let st = state.clone();
    let (_, vcx) = cx.add_window_view(move |w, cx| WorkbenchView::new(st, w, cx));
    vcx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
    state.update(vcx, |s, cx| s.open_file_tab(file.clone(), cx));
    settle(vcx);
    let height = |vcx: &mut gpui::VisualTestContext| {
        f32::from(vcx.debug_bounds("editor-panel").unwrap().size.height)
    };
    assert_eq!(height(vcx), 264.0);

    let edge = vcx.debug_bounds("editor-panel-edge").unwrap().center();
    let higher = edge - gpui::point(gpui::px(0.0), gpui::px(60.0));
    vcx.simulate_mouse_down(edge, gpui::MouseButton::Left, Modifiers::default());
    for at in [edge - gpui::point(gpui::px(0.0), gpui::px(20.0)), higher] {
        vcx.simulate_mouse_move(at, gpui::MouseButton::Left, Modifiers::default());
    }
    vcx.simulate_mouse_up(higher, gpui::MouseButton::Left, Modifiers::default());
    settle(vcx);
    assert_eq!(height(vcx), 324.0);
    let restarted = WorkbenchState::new(rt.clone());
    assert_eq!(restarted.editor_panel_height, 324.0);

    let fill = vcx.debug_bounds("term-fill-center").unwrap().center();
    vcx.simulate_click(fill, Modifiers::default());
    settle(vcx);
    assert!(height(vcx) > 700.0);
    assert!(vcx.debug_bounds("editor-panel-edge").is_none());

    state.update(vcx, |s, cx| s.open_file_tab(file, cx));
    settle(vcx);
    assert_eq!(height(vcx), 324.0, "an opened file shows above the panel");

    let fill = vcx.debug_bounds("term-fill-center").unwrap().center();
    vcx.simulate_click(fill, Modifiers::default());
    settle(vcx);
    assert!(height(vcx) > 700.0);
    state.update(vcx, |s, cx| {
        s.overlay = Some(ActiveOverlay::QuickOpen);
        cx.notify();
    });
    settle(vcx);
    vcx.simulate_input(":1");
    settle(vcx);
    vcx.simulate_keystrokes("enter");
    settle(vcx);
    assert_eq!(height(vcx), 324.0, "a line of the open file shows too");

    let side_bar = |vcx: &mut gpui::VisualTestContext| {
        vcx.executor().advance_clock(Duration::from_secs(1));
        settle(vcx);
        state.read_with(vcx, |s, _| (s.editor_tool_rail_width, s.sidebar_collapsed))
    };
    let click_edge = |vcx: &mut gpui::VisualTestContext, click_count| {
        let width = state.read_with(vcx, |s, _| s.editor_tool_rail_width);
        let position = gpui::point(gpui::px(54.0 + width), gpui::px(300.0));
        let (button, modifiers) = (gpui::MouseButton::Left, Modifiers::default());
        vcx.simulate_event(gpui::MouseDownEvent {
            position,
            modifiers,
            button,
            click_count,
            first_mouse: false,
        });
        vcx.simulate_event(gpui::MouseUpEvent {
            position,
            modifiers,
            button,
            click_count,
        });
    };
    state.update(vcx, |s, cx| s.set_editor_tool_rail_width(380.0, cx));
    settle(vcx);
    click_edge(vcx, 1);
    click_edge(vcx, 2);
    assert_eq!(side_bar(vcx), (300.0, false), "a double click resets it");
    click_edge(vcx, 1);
    assert_eq!(side_bar(vcx), (300.0, true), "one click hides it");
    let _ = rt.terminals().shutdown();
    let _ = fs::remove_dir_all(&base);
}

#[gpui::test]
fn output_tab_lists_git_commands_and_the_terminal_gets_the_keyboard_back(cx: &mut TestAppContext) {
    let (base, rt) = runtime(cx, "output");
    cx.update(sage_gpui::shell::register_keybindings);
    let repo = base.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let init = std::process::Command::new("git")
        .args(["init", "-q"])
        .arg(&repo)
        .status();
    assert!(init.unwrap().success());
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let pid = proj.id.clone();
    let file = |path: &str| ResourceRef {
        root_id: proj.roots[0].id.clone(),
        relative_path: path.into(),
    };
    let (shown, later) = (file("shown-file.rs"), file("later-file.rs"));
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        (s.active_project, s.window_mode, s.terminal_open) = (Some(proj), Editor, true);
        s
    });
    let st = state.clone();
    let (view, vcx) = cx.add_window_view(move |w, cx| WorkbenchView::new(st, w, cx));
    let click = |vcx: &mut VisualTestContext, selector| {
        let at = vcx.debug_bounds(selector).expect(selector).center();
        vcx.simulate_click(at, Modifiers::default());
        settle(vcx);
    };
    let copied = |vcx: &mut VisualTestContext| {
        vcx.executor().advance_clock(Duration::from_millis(600));
        settle(vcx);
        vcx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
        vcx.simulate_keystrokes("secondary-a secondary-c");
        vcx.simulate_keystrokes("right");
        vcx.read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default()
    };
    settle(vcx);
    let _ = rt.git_file_diff(&pid, &shown);
    click(vcx, "panel-tab-output");
    assert!(copied(vcx).contains("shown-file.rs"));
    let _ = rt.git_file_diff(&pid, &later);
    assert!(copied(vcx).contains("later-file.rs"), "lists it while open");
    vcx.simulate_input("typed");
    assert!(!copied(vcx).contains("typed"));

    click(vcx, "output-clear");
    assert!(!copied(vcx).contains("file.rs"));

    for (keys, shows_output) in [
        ("secondary-shift-u", false),
        ("secondary-j", false),
        ("secondary-shift-u", true),
        ("secondary-shift-u", false),
        ("secondary-shift-u", true),
    ] {
        vcx.simulate_keystrokes(keys);
        settle(vcx);
        assert_eq!(vcx.debug_bounds("panel-output").is_some(), shows_output);
    }
    assert!(!copied(vcx).contains("file.rs"));
    click(vcx, "panel-tab-terminal");
    let terminal = view.read_with(vcx, |view, cx| view.terminal_focus_handle(cx));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !vcx.update(|window, _| terminal.is_focused(window)) {
        assert!(
            Instant::now() < deadline,
            "the shell gets the keyboard back"
        );
        settle(vcx);
        std::thread::sleep(Duration::from_millis(25));
    }
    let _ = rt.terminals().shutdown();
    let _ = fs::remove_dir_all(&base);
}

#[gpui::test]
fn terminals_are_listed_beside_the_shell_from_the_second_one_on(cx: &mut TestAppContext) {
    let (base, rt) = runtime(cx, "terminals");
    cx.update(sage_gpui::shell::register_keybindings);
    fs::create_dir_all(base.join("repo")).unwrap();
    fs::write(base.join("repo/notes.txt"), "one\n").unwrap();
    let project = rt.create_project(&base.join("repo")).unwrap().project;
    let file = ResourceRef {
        root_id: project.as_ref().unwrap().roots[0].id.clone(),
        relative_path: "notes.txt".into(),
    };
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        (s.active_project, s.window_mode, s.terminal_open) = (project, Editor, true);
        s
    });
    let st = state.clone();
    let (view, vcx) = cx.add_window_view(move |w, cx| WorkbenchView::new(st, w, cx));
    let terminal = view.read_with(vcx, |view, cx| view.terminal_focus_handle(cx));
    let wait_for = |vcx: &mut VisualTestContext, shells: usize, active: &'static str| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while rt.terminals().active_session_count().unwrap() != shells
            || vcx.debug_bounds(active).is_none()
        {
            assert!(Instant::now() < deadline, "{shells} shells with {active}");
            settle(vcx);
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(vcx.debug_bounds("term-tab-list").is_some(), shells > 1);
    };
    let click = |vcx: &mut VisualTestContext, selector: &'static str| {
        let at = vcx.debug_bounds(selector).expect(selector).center();
        vcx.simulate_click(at, Modifiers::default());
        settle(vcx);
    };
    wait_for(vcx, 1, "term-tab-close-1");

    vcx.update(|window, cx| window.focus(&terminal, cx));
    let shown = |vcx: &mut VisualTestContext| {
        vcx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
        vcx.dispatch_action(SelectAll);
        vcx.dispatch_action(Copy);
        let copied = vcx.read_from_clipboard().and_then(|copied| copied.text());
        copied.unwrap_or_default()
    };
    let wait_until = |vcx: &mut VisualTestContext, what: &str, done: &dyn Fn(&str) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let text = shown(vcx);
            if done(&text) {
                return text;
            }
            assert!(Instant::now() < deadline, "{what}: {text:?}");
            settle(vcx);
            std::thread::sleep(Duration::from_millis(25));
        }
    };
    let echo = |vcx: &mut VisualTestContext, word: &str| {
        vcx.simulate_input(&format!("echo {word}"));
        vcx.simulate_keystrokes("enter");
        let line = format!("\n{word}");
        wait_until(vcx, "a prompt after the output", &|text| {
            (text.trim().rsplit_once(&line)).is_some_and(|(_, prompt)| !prompt.is_empty())
        })
    };
    let only_new_at_top = |text: &str| {
        !text.is_empty() && !text.starts_with(char::is_whitespace) && !text.contains("old")
    };
    echo(vcx, "old");
    vcx.dispatch_action(TerminalCommand::Clear);
    wait_until(vcx, "the prompt alone at the top", &only_new_at_top);
    let after = echo(vcx, "new");
    assert!(only_new_at_top(&after), "{after:?}");
    vcx.simulate_keystrokes("secondary-shift-`");
    wait_for(vcx, 2, "term-tab-close-2");
    click(vcx, "term-shells");
    vcx.simulate_keystrokes("down enter");
    vcx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("enter").unwrap(),
    });
    wait_for(vcx, 3, "term-tab-close-3");
    click(vcx, "term-shells");
    vcx.simulate_keystrokes("escape");
    settle(vcx);
    assert!(vcx.update(|window, _| terminal.is_focused(window)));

    click(vcx, "term-row-1");
    wait_for(vcx, 3, "term-tab-close-1");
    let top = |vcx: &mut VisualTestContext, row| vcx.debug_bounds(row).unwrap().top();
    vcx.dispatch_action(TerminalCommand::MoveDown);
    settle(vcx);
    assert!(top(vcx, "term-row-2") < top(vcx, "term-row-1"));
    vcx.dispatch_action(TerminalCommand::Rename);
    settle(vcx);
    click(vcx, "term-row-1");
    assert!(vcx.update(|window, _| !terminal.is_focused(window)));
    vcx.simulate_keystrokes("escape");
    settle(vcx);
    assert!(vcx.update(|window, _| terminal.is_focused(window)));
    let row = vcx.debug_bounds("term-row-2").unwrap().center();
    vcx.simulate_mouse_move(row, None, Modifiers::default());
    settle(vcx);
    let bin = vcx.debug_bounds("term-row-kill-2").unwrap().center();
    for click_count in 1..=2 {
        let (button, modifiers) = (MouseButton::Left, Modifiers::default());
        vcx.simulate_event(MouseDownEvent {
            position: bin,
            modifiers,
            button,
            click_count,
            first_mouse: false,
        });
        vcx.simulate_event(MouseUpEvent {
            position: bin,
            modifiers,
            button,
            click_count,
        });
        settle(vcx);
    }
    wait_for(vcx, 2, "term-tab-close-1");
    assert!(vcx.debug_bounds("term-row-2").is_none());
    vcx.update(|window, _| window.activate_window());
    state.update(vcx, |s, cx| s.open_file_tab(file, cx));
    settle(vcx);
    vcx.dispatch_action(OutputCommand::Show);
    vcx.dispatch_action(TerminalCommand::Rename);
    settle(vcx);
    vcx.simulate_keystrokes("f1");
    settle(vcx);
    vcx.simulate_input("kill the active");
    settle(vcx);
    vcx.simulate_keystrokes("enter");
    wait_for(vcx, 1, "term-tab-close-3");
    assert!(vcx.update(|window, _| terminal.is_focused(window)));
    click(vcx, "term-tab-close-3");
    assert!(!state.read_with(vcx, |s, _| s.terminal_open));

    let _ = rt.terminals().shutdown();
    let _ = fs::remove_dir_all(&base);
}
