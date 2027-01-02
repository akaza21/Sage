use std::fs;
use std::time::Duration;

use gpui::{
    AppContext as _, KeyUpEvent, Keystroke, Modifiers, MouseButton, TestAppContext,
    VisualTestContext, point, px,
};
use gpui_component::input::{Copy, SelectAll};
use sage_domain::chat::WorkbenchWindowMode::{Agent, Editor};
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{PendingTerminalCommand, RightPaneLens, WorkbenchState};
use sage_gpui_core::terminal::{
    TabPhase, TerminalDock, TerminalProjectAuthority, TerminalTabRegistry,
};
use sage_test_support::TestTempDir;

use crate::editor_steps::{click, settle, wait_until};

#[gpui::test]
fn editor_dock_sleeps_idle_shells_and_keeps_used_and_agent_shells(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let base = TestTempDir::new("sage-dock");
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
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
        wait_until(vcx, why, |_| {
            rt.engine().terminals().active_session_count().unwrap() == want
        });
    };
    step(vcx, None, 1, "editor auto-starts a shell");
    step(vcx, Some(Agent), 0, "idle editor shell sleeps on leave");
    step(vcx, Some(Editor), 1, "returning to editor wakes a shell");
    state.update(vcx, |s, cx| {
        let (command, hint) = ("echo kept".into(), "".into());
        s.pending_terminal_command = Some(PendingTerminalCommand {
            command,
            hint,
            resolved_executable: None,
            follow_up: None,
        });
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
    click(vcx, "term-new-session");
    step(vcx, None, 3, "a second shell in the project");
    state.update(vcx, |s, cx| {
        s.active_project = Some(a);
        cx.notify();
    });
    settle(vcx);
    let release_enter = |vcx: &mut VisualTestContext| {
        let keystroke = Keystroke::parse("enter").unwrap();
        vcx.simulate_event(KeyUpEvent { keystroke });
    };
    click(vcx, "term-other-projects-btn");
    vcx.simulate_keystrokes("down enter");
    release_enter(vcx);
    settle(vcx);
    step(vcx, None, 2, "the menu's first key press closes one shell");

    let terminal = point(px(300.), px(300.));
    vcx.simulate_click(terminal, Modifiers::default());
    let shown = |vcx: &mut VisualTestContext| {
        vcx.dispatch_action(SelectAll);
        vcx.dispatch_action(Copy);
        let copied = vcx.read_from_clipboard().and_then(|copied| copied.text());
        copied.unwrap_or_default()
    };
    let echo = |vcx: &mut VisualTestContext, word: &str| {
        vcx.simulate_input(&format!("echo {word}"));
        vcx.simulate_keystrokes("enter");
        wait_until(vcx, "a prompt after the output", |vcx| {
            let text = shown(vcx);
            let after = text.trim().rsplit_once(&format!("\n{word}"));
            after.is_some_and(|(_, prompt)| !prompt.is_empty())
        });
    };
    echo(vcx, "old");
    let clear = |vcx: &mut VisualTestContext| {
        vcx.simulate_mouse_down(terminal, MouseButton::Right, Modifiers::default());
        settle(vcx);
        vcx.simulate_keystrokes("up enter");
        release_enter(vcx);
    };
    clear(vcx);
    settle(vcx);
    wait_until(vcx, "the prompt after Clear", |vcx| {
        let left = shown(vcx);
        assert!(!left.contains("old"), "{left:?}");
        !left.trim().is_empty()
    });
    echo(vcx, "new");
    let after = shown(vcx);
    let blank_top = after.starts_with(['\r', '\n']);
    assert!(!blank_top && !after.contains("old"), "{after:?}");
    clear(vcx);
    echo(vcx, "fast");
    let after = shown(vcx);
    let blank_top = after.starts_with(['\r', '\n']);
    assert!(!blank_top && !after.contains("new"), "{after:?}");

    vcx.simulate_input("echo safe");
    click(vcx, "panel-tab-problems");
    vcx.simulate_keystrokes("ctrl-c x");
    click(vcx, "panel-tab-terminal");
    vcx.simulate_keystrokes("enter");
    wait_until(vcx, "the waiting command is still there", |vcx| {
        shown(vcx).contains("\nsafe")
    });

    let c = base.join("c");
    fs::create_dir_all(&c).unwrap();
    let c = rt.create_project(&c).unwrap().project.unwrap();
    click(vcx, "panel-tab-output");
    for mode in [Agent, Editor] {
        state.update(vcx, |s, cx| s.set_window_mode(mode, cx));
        settle(vcx);
    }
    let _ = rt.graph_refs(&c.id, &c.roots[0].id);
    vcx.executor().advance_clock(Duration::from_secs(1));
    settle(vcx);
    click(vcx, "panel-output");
    let after = shown(vcx);
    assert!(after.contains("c> git"), "Output went quiet: {after:?}");

    let shells = rt.engine().terminals().active_session_count().unwrap();
    state.update(vcx, |s, cx| {
        s.active_project = Some(c.clone());
        cx.notify();
    });
    settle(vcx);
    state.update(vcx, |s, cx| {
        s.right_pane_open = true;
        s.open_right_pane_lens(RightPaneLens::Terminal, cx);
    });
    let why = "the Agent pane starts a shell in a project first seen behind Output";
    step(vcx, Some(Agent), shells + 1, why);

    let more = base.join("more");
    fs::create_dir_all(&more).unwrap();
    let with_more = rt.add_project_root(&c.id, &more).unwrap();
    for (project, running) in [(with_more, shells + 1), (c, shells)] {
        state.update(vcx, |s, cx| {
            s.active_project = Some(project);
            cx.notify();
        });
        settle(vcx);
        let count = rt.engine().terminals().active_session_count().unwrap();
        assert_eq!(count, running);
    }
    let _ = rt.engine().terminals().shutdown();
}

#[test]
fn terminals_open_past_previous_limits_across_projects() {
    let authority = TerminalProjectAuthority::new(None);
    let mut registry = TerminalTabRegistry::default();
    for project in ["a", "b"] {
        authority.sync_project(Some(project));
        let scope = authority.current_scope().unwrap();
        for _ in 0..6 {
            let shell = registry.begin_spawn(&scope, None);
            registry.complete_spawn(shell, &scope, &authority);
        }
    }
    assert_eq!(registry.total_count(), 12);
    assert_eq!(registry.project_count("a"), 6);
    assert_eq!(registry.project_count("b"), 6);

    registry.mark_ended(2);
    registry.mark_ended(8);
    let outside = registry.tabs_outside("c");
    assert_eq!(outside.len(), 12);
    assert!(
        outside
            .iter()
            .any(|slot| slot.tab_id == 2 && slot.phase == TabPhase::Ended)
    );
    assert!(
        outside
            .iter()
            .any(|slot| slot.tab_id == 8 && slot.phase == TabPhase::Ended)
    );
}

#[gpui::test]
fn auto_start_stops_at_eight_while_manual_open_stays_uncapped(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let base = TestTempDir::new("sage-dock-auto-cap");
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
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
    let window_state = state.clone();
    let window = cx.add_window(move |w, cx| {
        let dock = cx.new(|cx| TerminalDock::new(window_state, w, cx));
        gpui_component::Root::new(dock, w, cx)
    });
    let vcx = &mut VisualTestContext::from_window(window.into(), cx);
    wait_until(vcx, "initial auto-started shell", |_| {
        rt.engine().terminals().active_session_count().unwrap() == 1
    });
    for _ in 0..7 {
        click(vcx, "term-new-session");
    }
    wait_until(vcx, "8 open terminals", |_| {
        rt.engine().terminals().active_session_count().unwrap() == 8
    });
    state.update(vcx, |s, cx| {
        s.active_project = Some(b);
        cx.notify();
    });
    settle(vcx);
    assert_eq!(rt.engine().terminals().active_session_count().unwrap(), 8);
    click(vcx, "term-new-session");
    wait_until(vcx, "manual open exceeds 8", |_| {
        rt.engine().terminals().active_session_count().unwrap() == 9
    });
    let _ = rt.engine().terminals().shutdown();
}

#[gpui::test]
fn device_name_terminal_title_osc7_and_ps1_policy_hint_contracts(cx: &mut TestAppContext) {
    use sage_gpui_core::terminal::links::parse_osc7_remote_path_for_host;
    use sage_gpui_core::terminal::{
        detect_powershell_ps1_policy_block, format_terminal_title_for_device,
    };
    use sage_host_protocol::id::RemoteOsKind;

    for (title, os_host, display, want) in [
        (
            "akaza@AKAZA: ~/Sage",
            Some("AKAZA"),
            "Akaza Studio",
            "akaza@Akaza Studio: ~/Sage",
        ),
        (
            "user@AKAZA.local: ~/repo",
            Some("AKAZA.local"),
            "Akaza Studio",
            "user@Akaza Studio: ~/repo",
        ),
        (
            "vim akaza_notes.md",
            Some("AKAZA"),
            "Akaza Studio",
            "vim akaza_notes.md",
        ),
        (
            "akaza@AKAZA: ~/Sage",
            Some("AKAZA"),
            "AKAZA",
            "akaza@AKAZA: ~/Sage",
        ),
    ] {
        assert_eq!(
            format_terminal_title_for_device(title, os_host, display),
            want,
            "{title}"
        );
    }

    assert!(
        parse_osc7_remote_path_for_host(
            "file://AKAZA/home/u/repo",
            RemoteOsKind::Linux,
            Some("AKAZA"),
        )
        .is_some()
    );
    assert!(
        parse_osc7_remote_path_for_host(
            "file://Akaza%20Studio/home/u/repo",
            RemoteOsKind::Linux,
            Some("AKAZA"),
        )
        .is_none()
    );
    assert!(
        parse_osc7_remote_path_for_host(
            "file://AkazaStudio/home/u/repo",
            RemoteOsKind::Linux,
            Some("Akaza Studio"),
        )
        .is_none()
    );

    let ps1_err = "\x1b[31mclaude : File C:\\Users\\me\\AppData\\Roaming\\npm\\claude.ps1\r\n\
                   cannot be loaded because running scripts is disabled on this system.\x1b[0m";
    let hint = detect_powershell_ps1_policy_block(ps1_err)
        .expect("PowerShell .ps1 policy block must emit a .cmd hint");
    assert_eq!(
        hint,
        "PowerShell blocked claude.ps1 under your execution policy. Run claude.cmd instead."
    );
    assert!(!hint.to_ascii_lowercase().contains("executionpolicy"));
    assert_eq!(detect_powershell_ps1_policy_block("all good"), None);

    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let base = TestTempDir::new("sage-dock-onboard-devname");
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.active_project = None;
        s.window_mode = Agent;
        s
    });
    let window = cx.add_window(|w, cx| {
        let dock = cx.new(|cx| TerminalDock::new(state.clone(), w, cx));
        gpui_component::Root::new(dock, w, cx)
    });
    let vcx = &mut VisualTestContext::from_window(window.into(), cx);
    state.update(vcx, |s, cx| {
        s.install_harness_in_terminal(
            "codex".into(),
            "Codex".into(),
            "echo install-ready".into(),
            cx,
        );
    });
    wait_until(
        vcx,
        "zero-project Onboarding install opens terminal",
        |_| rt.engine().terminals().active_session_count().unwrap() == 1,
    );

    state.update(vcx, |s, cx| {
        assert!(s.rename_local_device(Some("Akaza Studio"), cx));
        s.set_window_mode(Editor, cx);
        s.terminal_open = true;
        cx.notify();
    });
    settle(vcx);
    assert!(
        vcx.debug_bounds("term-host-label").is_some(),
        "Editor terminal header must surface custom Device Name pill"
    );
    let _ = rt.engine().terminals().shutdown();
}
