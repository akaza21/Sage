use std::fs;

use gpui::{AppContext as _, KeyUpEvent, Keystroke, TestAppContext, VisualTestContext};
use sage_domain::chat::WorkbenchWindowMode::{Agent, Editor};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::state::{PendingTerminalCommand, RightPaneLens, WorkbenchState};
use sage_gpui::terminal::{
    MAX_TERMINAL_TABS, TerminalCapacityError, TerminalDock, TerminalProjectAuthority,
    TerminalTabRegistry,
};
use sage_test_support::TestTempDir;

mod editor_steps;
use editor_steps::{click, settle, wait_until};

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
            rt.terminals().active_session_count().unwrap() == want
        });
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
    click(vcx, "term-new-session");
    step(vcx, None, 3, "a second shell in the project");
    state.update(vcx, |s, cx| {
        s.active_project = Some(a);
        cx.notify();
    });
    settle(vcx);
    click(vcx, "term-other-projects-btn");
    vcx.simulate_keystrokes("down enter");
    vcx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("enter").unwrap(),
    });
    settle(vcx);
    step(vcx, None, 2, "the menu's first key press closes one shell");
    let _ = rt.terminals().shutdown();
}

#[test]
fn a_full_terminal_list_gives_up_only_the_oldest_shell_that_ended() {
    let authority = TerminalProjectAuthority::new(None);
    let mut registry = TerminalTabRegistry::new();
    for project in ["a", "b"] {
        authority.sync_project(Some(project));
        let scope = authority.current_scope().unwrap();
        for _ in 0..4 {
            let shell = registry.begin_spawn(&scope, None).unwrap();
            registry.complete_spawn(shell.tab_id, &scope, &authority);
        }
    }
    assert_eq!(registry.total_count(), MAX_TERMINAL_TABS);
    assert_eq!(registry.reap_oldest_exited_background("c"), None);
    let refused = registry.can_spawn_for("c");
    assert_eq!(refused, Err(TerminalCapacityError::GlobalLimit));

    registry.mark_ended(2);
    registry.mark_ended(5);
    assert_eq!(registry.reap_oldest_exited_background("c"), Some(2));
    assert!(registry.can_spawn_for("c").is_ok());
    let left = registry.other_project_tabs("c");
    assert_eq!(left.len(), MAX_TERMINAL_TABS - 1);
    assert!(left.iter().any(|(id, _, _, ended)| *id == 5 && *ended));
}
