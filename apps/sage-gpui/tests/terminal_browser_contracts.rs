//! Black-box contract tests for Wave 9 Lane 4 (`w9-terminal-browser`):
//! 1. S-58 / N1: switching active projects preserves running terminals in Project A without
//!    killing them, filters visible tabs per project, reaps only removed/reloaded projects,
//!    and enforces hard caps (4 per project, 8 global).
//! 2. S-58 / N1 spawn race: closing a pending tab or removing/reloading its project before
//!    an in-flight spawn completes returns `Terminate` (zero dead tab, zero orphan shell).
//! 3. S-19: headless Chromium launch args bind strictly to loopback (`127.0.0.1` + ephemeral
//!    port `0`) without wildcard `--remote-allow-origins`, and warm-start respects the 60 s
//!    idle-sleep teardown so unused Preview holds 0 MB RAM.

use std::path::Path;
use std::time::Duration;

use sage_gpui::browser::{
    BROWSER_WARM_IDLE_SLEEP, PreviewWarmLifecycle, PreviewWarmState, build_chromium_launch_args,
};
use sage_gpui::terminal::{
    CompleteSpawnOutcome, HOME_TERMINAL_PROJECT_ID, MAX_TERMINAL_TABS, MAX_TERMINALS_PER_PROJECT,
    TerminalCapacityError, TerminalProjectAuthority, TerminalTabRegistry,
};
use sage_terminal::TerminalError;

#[test]
fn terminal_project_switch_preserves_running_sessions_and_enforces_caps() {
    let auth = TerminalProjectAuthority::new(Some("proj-a"));
    let mut reg = TerminalTabRegistry::new();

    // Start a dev server terminal in Project A.
    let scope_a = auth.current_scope().expect("scope a");
    let pending_a = reg.begin_spawn(&scope_a, None).expect("spawn a");
    assert_eq!(
        reg.visible_tab_ids("proj-a"),
        vec![(pending_a.tab_id, true)]
    );
    let attached_a = reg.complete_spawn(pending_a.tab_id, &scope_a, &auth);
    assert!(matches!(
        attached_a,
        CompleteSpawnOutcome::Attach { tab_id, .. } if tab_id == pending_a.tab_id
    ));

    // Switch to Project B and then to a projectless chat (Home): Project A stays alive and authorized.
    auth.sync_project(Some("proj-b")).expect("switch to b");
    let scope_b = auth.current_scope().expect("scope b");
    assert!(auth.authorize(&scope_a.project, scope_a.generation).is_ok());
    assert!(reg.visible_tab_ids("proj-b").is_empty());

    let pending_b = reg.begin_spawn(&scope_b, None).expect("spawn b");
    assert!(matches!(
        reg.complete_spawn(pending_b.tab_id, &scope_b, &auth),
        CompleteSpawnOutcome::Attach { .. }
    ));

    auth.sync_project(None).expect("switch to home");
    assert_eq!(auth.active_project_key(), HOME_TERMINAL_PROJECT_ID);
    assert!(auth.authorize(&scope_a.project, scope_a.generation).is_ok());
    assert!(auth.authorize(&scope_b.project, scope_b.generation).is_ok());

    // Switching back to Project A restores its running tab without altering its generation.
    let back_a = auth.sync_project(Some("proj-a")).expect("back to a");
    assert_eq!(back_a.1, scope_a.generation);
    assert_eq!(reg.active_tab_id("proj-a"), Some(pending_a.tab_id));

    // Per-project cap = 4; global cap across projects = 8.
    for _ in 1..MAX_TERMINALS_PER_PROJECT {
        let p = reg
            .begin_spawn(&scope_a, None)
            .expect("within per-project cap");
        assert!(matches!(
            reg.complete_spawn(p.tab_id, &scope_a, &auth),
            CompleteSpawnOutcome::Attach { .. }
        ));
    }
    assert_eq!(
        reg.begin_spawn(&scope_a, None),
        Err(TerminalCapacityError::PerProjectLimit)
    );

    // Fill remaining global slots across Project B (already has 1) and Project C.
    for _ in 1..MAX_TERMINALS_PER_PROJECT {
        let p = reg.begin_spawn(&scope_b, None).expect("fill b");
        assert!(matches!(
            reg.complete_spawn(p.tab_id, &scope_b, &auth),
            CompleteSpawnOutcome::Attach { .. }
        ));
    }
    assert_eq!(reg.total_count(), MAX_TERMINAL_TABS);
    auth.sync_project(Some("proj-c")).expect("switch to c");
    let scope_c = auth.current_scope().expect("scope c");
    assert_eq!(
        reg.begin_spawn(&scope_c, None),
        Err(TerminalCapacityError::GlobalLimit)
    );

    // Reaping Project A removes only Project A's tabs and revokes only Project A.
    let removed = auth.reconcile_live_projects(&["proj-b".to_owned(), "proj-c".to_owned()]);
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].as_str(), "proj-a");
    let reaped_ids = reg.reap_project("proj-a");
    assert_eq!(reaped_ids.len(), MAX_TERMINALS_PER_PROJECT);
    assert_eq!(
        auth.authorize(&scope_a.project, scope_a.generation),
        Err(TerminalError::InvalidScope)
    );
    assert!(auth.authorize(&scope_b.project, scope_b.generation).is_ok());
    assert_eq!(reg.project_count("proj-b"), MAX_TERMINALS_PER_PROJECT);
}

#[test]
fn terminal_inflight_spawn_cancelled_on_close_or_reload_without_dead_tab() {
    let auth = TerminalProjectAuthority::new(Some("proj-a"));
    let mut reg = TerminalTabRegistry::new();
    let scope_a = auth.current_scope().expect("scope a");

    // Case 1: User closes the pending tab while shell spawn is still in flight.
    let pending_close = reg.begin_spawn(&scope_a, None).expect("spawn 1");
    assert_eq!(
        reg.close_tab(pending_close.tab_id),
        Some("proj-a".to_owned())
    );
    assert_eq!(
        reg.complete_spawn(pending_close.tab_id, &scope_a, &auth),
        CompleteSpawnOutcome::Terminate
    );
    assert_eq!(reg.total_count(), 0);

    // Case 2: Project A is switched away while spawning; spawn still attaches cleanly to Project A.
    let pending_switch = reg
        .begin_spawn(&scope_a, Some("npm run dev".to_owned()))
        .expect("spawn 2");
    auth.sync_project(Some("proj-b")).expect("switch to b");
    assert_eq!(
        reg.complete_spawn(pending_switch.tab_id, &scope_a, &auth),
        CompleteSpawnOutcome::Attach {
            tab_id: pending_switch.tab_id,
            project_id: "proj-a".to_owned(),
            generation: scope_a.generation,
            queued_command: Some("npm run dev".to_owned()),
        }
    );
    assert_eq!(reg.active_tab_id("proj-a"), Some(pending_switch.tab_id));
    assert_eq!(reg.active_tab_id("proj-b"), None);

    // Case 3: Project A is reloaded while another spawn is in flight -> old generation terminates.
    let pending_reload = reg.begin_spawn(&scope_a, None).expect("spawn 3");
    let (_, next_gen) = auth.reload_project("proj-a").expect("reload a");
    assert_ne!(next_gen, scope_a.generation);
    assert_eq!(
        reg.complete_spawn(pending_reload.tab_id, &scope_a, &auth),
        CompleteSpawnOutcome::Terminate
    );
    assert_eq!(reg.visible_tab_ids("proj-a").len(), 1);
}

#[test]
fn browser_chromium_launch_args_loopback_hardening_and_warm_start_idle_sleep() {
    let profile = Path::new("/tmp/sage-cdp-contract-test");
    let args = build_chromium_launch_args(profile, 1280, 800);

    assert!(
        args.iter()
            .any(|a| a == "--remote-debugging-address=127.0.0.1"),
        "must bind DevTools strictly to 127.0.0.1: {args:?}"
    );
    assert!(
        args.iter().any(|a| a == "--remote-debugging-port=0"),
        "must request an ephemeral DevTools port: {args:?}"
    );
    for forbidden in ["--remote-allow-origins", "0.0.0.0"] {
        assert!(
            !args.iter().any(|a| a.contains(forbidden)),
            "must never pass forbidden arg {forbidden:?}: {args:?}"
        );
    }
    assert!(args.iter().any(|a| a == "--window-size=1280,800"));
    assert!(
        args.iter()
            .any(|a| a == &format!("--user-data-dir={}", profile.display()))
    );

    // Warm-start lifecycle: 0 MB when hidden/cold, warms on visible/focus, tears down at 60 s idle.
    assert_eq!(BROWSER_WARM_IDLE_SLEEP, Duration::from_secs(60));
    let mut warm = PreviewWarmLifecycle::new();
    assert_eq!(warm.state(), PreviewWarmState::Cold);
    assert!(!warm.request_warm_start(false, true));

    assert!(warm.request_warm_start(true, false));
    assert_eq!(warm.state(), PreviewWarmState::Warming);
    assert!(!warm.request_warm_start(true, true));
    warm.on_warm_ready();
    assert_eq!(warm.state(), PreviewWarmState::WarmReady);

    // 60 s standby idle timeout reclaims the warm engine back to Cold (0 MB RAM).
    assert!(warm.on_warm_idle_timeout());
    assert_eq!(warm.state(), PreviewWarmState::Cold);

    // Active navigation is never torn down by the standby warm-idle timeout.
    assert!(warm.request_warm_start(true, true));
    warm.on_navigate();
    assert_eq!(warm.state(), PreviewWarmState::Active);
    assert!(!warm.on_warm_idle_timeout());
    assert_eq!(warm.state(), PreviewWarmState::Active);

    // Explicit user stop blocks passive auto-warm, but explicit URL focus re-enables warm-start.
    warm.on_user_stop();
    assert_eq!(warm.state(), PreviewWarmState::UserStopped);
    assert!(!warm.request_warm_start(true, false));
    assert!(warm.request_warm_start(true, true));
    assert_eq!(warm.state(), PreviewWarmState::Warming);
}

#[gpui::test]
fn w16_6_terminal_empty_state_button_contrast_and_projectless_agent_behavior(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::{AppContext as _, Background, Focusable as _, VisualTestContext};
    use gpui_component::Theme;
    use sage_domain::chat::WorkbenchWindowMode;
    use sage_gpui::popover::PopoverDismissRegistry;
    use sage_gpui::runtime::BackendRuntime;
    use sage_gpui::state::{RightPaneLens, WorkbenchState};
    use sage_gpui::terminal::TerminalDock;
    use sage_gpui::theme::{DarkThemePreset, apply_sage_theme_preset};
    use sage_workbench_store::UiTheme;

    cx.executor().allow_parking();
    cx.update(gpui_component::init);

    // 1. Root-cause contract: `apply_sage_theme_preset` syncs `Theme::tokens.button_primary`
    //    from `Theme::colors.button_primary` across Dark, Obsidian Dark, and Light themes.
    for (theme, preset) in [
        (UiTheme::Dark, DarkThemePreset::Warm),
        (UiTheme::Dark, DarkThemePreset::Original),
        (UiTheme::Light, DarkThemePreset::Warm),
    ] {
        cx.update(|cx| {
            apply_sage_theme_preset(theme, preset, None, cx);
            let global = Theme::global(cx);
            assert_eq!(
                global.tokens.button_primary.background,
                Background::from(global.button_primary),
                "tokens.button_primary must stay synced ({theme:?}/{preset:?})"
            );
            assert_eq!(
                global.tokens.button_primary_hover.background,
                Background::from(global.button_primary_hover),
                "tokens.button_primary_hover must stay synced ({theme:?}/{preset:?})"
            );
            assert!(
                (global.button_primary.l - global.button_primary_foreground.l).abs() >= 0.30,
                "Button::primary() contrast too low ({theme:?}/{preset:?})"
            );
        });
    }

    // 2. Real TerminalDock + BackendRuntime: projectless Agent mode spawns no shell and steals
    //    no focus at startup.
    let profile = std::env::temp_dir().join(format!("sage-w20-term-{}", uuid::Uuid::new_v4()));
    let mut projects = Vec::new();
    let mut list_items = Vec::new();
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    for i in 0..=MAX_TERMINAL_TABS {
        let dir = profile.join(format!("repo-{i}"));
        std::fs::create_dir_all(&dir).expect("create temp repo");
        let snap = runtime.create_project(&dir).expect("register project");
        let active = snap.project.expect("created active project");
        let item = snap
            .projects
            .into_iter()
            .find(|p| p.id == active.id)
            .expect("project list item");
        projects.push(active);
        list_items.push(item);
    }

    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        s.window_mode = WorkbenchWindowMode::Agent;
        s.projects = list_items.clone();
        s.active_project = None;
        s.right_pane_open = true;
        s.right_pane_lens = RightPaneLens::Terminal;
        cx.notify();
    });

    let mut dock_ent = None;
    let window = cx.add_window(|window, cx| {
        let dock = cx.new(|cx| TerminalDock::new(state.clone(), window, cx));
        dock_ent = Some(dock.clone());
        gpui_component::Root::new(dock, window, cx)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    let dock = dock_ent.expect("terminal dock entity");
    let dock_focus = dock.read_with(&vcx, |d, cx| d.focus_handle(cx));

    for theme in [UiTheme::Dark, UiTheme::Light] {
        state.update(&mut vcx, |s, cx| {
            s.theme = theme;
            cx.notify();
        });
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    }
    assert_eq!(
        runtime.terminals().active_session_count().unwrap(),
        0,
        "projectless Agent chat must not spawn a stray home shell"
    );
    assert_ne!(
        vcx.update(|win, cx| win.focused(cx)),
        Some(dock_focus.clone()),
        "terminal restored visible at startup must not steal focus"
    );
    assert!(!vcx.update(|_, cx| PopoverDismissRegistry::dismiss_all(cx)));

    let wait_sessions = |vcx: &mut VisualTestContext, rt: &BackendRuntime, expected: usize| {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            vcx.run_until_parked();
            vcx.update(|window, cx| window.draw(cx).clear(cx));
            let count = rt.terminals().active_session_count().unwrap();
            if count == expected {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for {expected} active shells (saw {count})"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    };

    // 3. Switching to a registered project spawns a real shell without stealing focus.
    state.update(&mut vcx, |s, cx| {
        s.active_project = Some(projects[0].clone());
        cx.notify();
    });
    wait_sessions(&mut vcx, &runtime, 1);
    assert_ne!(
        vcx.update(|win, cx| win.focused(cx)),
        Some(dock_focus.clone()),
        "project switch must not steal focus"
    );

    // 4. Reopening the terminal (Ctrl+J twice: hidden -> visible) focuses the existing shell.
    state.update(&mut vcx, |s, cx| {
        s.window_mode = WorkbenchWindowMode::Editor;
        s.terminal_open = false;
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.blur(cx);
        window.draw(cx).clear(cx);
    });
    state.update(&mut vcx, |s, cx| {
        s.terminal_open = true;
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|win, cx| win.focused(cx)),
        Some(dock_focus),
        "reopening the terminal must focus the existing shell"
    );
    assert_eq!(runtime.terminals().active_session_count().unwrap(), 1);

    // 5. Auto-start fills up to the global cap (8) across projects, respects the cap on project 9
    //    without popping the other-projects menu unasked, and never retries project 9 after room
    //    frees up (at most once per project per app session).
    for (idx, proj) in projects.iter().enumerate().take(MAX_TERMINAL_TABS).skip(1) {
        state.update(&mut vcx, |s, cx| {
            s.active_project = Some(proj.clone());
            cx.notify();
        });
        wait_sessions(&mut vcx, &runtime, idx + 1);
    }
    state.update(&mut vcx, |s, cx| {
        s.active_project = Some(projects[MAX_TERMINAL_TABS].clone());
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        runtime.terminals().active_session_count().unwrap(),
        MAX_TERMINAL_TABS,
        "global terminal cap must be respected"
    );
    assert!(
        !vcx.update(|_, cx| PopoverDismissRegistry::dismiss_all(cx)),
        "auto-start at cap must never pop the other-projects menu unasked"
    );

    // Remove one filled project so a slot frees up, then revisit project 9: must not auto-start again.
    let dropped_id = projects[MAX_TERMINAL_TABS - 1].id.clone();
    state.update(&mut vcx, |s, cx| {
        s.projects.retain(|p| p.id != dropped_id);
        s.active_project = Some(projects[0].clone());
        cx.notify();
    });
    wait_sessions(&mut vcx, &runtime, MAX_TERMINAL_TABS - 1);
    state.update(&mut vcx, |s, cx| {
        s.active_project = Some(projects[MAX_TERMINAL_TABS].clone());
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        runtime.terminals().active_session_count().unwrap(),
        MAX_TERMINAL_TABS - 1,
        "auto-start must fire at most once per project per app session"
    );

    let _ = runtime.terminals().shutdown();
    let _ = std::fs::remove_dir_all(profile);
}
