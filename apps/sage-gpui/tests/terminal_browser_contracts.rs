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
    use gpui::{AppContext as _, Background, VisualTestContext};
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
    //    across Dark, Obsidian Dark, and Light themes with >= 0.30 luminance contrast.
    for (theme, preset) in [
        (UiTheme::Dark, DarkThemePreset::Warm),
        (UiTheme::Dark, DarkThemePreset::Original),
        (UiTheme::Light, DarkThemePreset::Warm),
    ] {
        cx.update(|cx| {
            apply_sage_theme_preset(theme, preset, None, cx);
            let g = Theme::global(cx);
            assert_eq!(
                g.tokens.button_primary.background,
                Background::from(g.button_primary)
            );
            assert_eq!(
                g.tokens.button_primary_hover.background,
                Background::from(g.button_primary_hover)
            );
            assert!((g.button_primary.l - g.button_primary_foreground.l).abs() >= 0.30);
        });
    }

    // 2. Real TerminalDock + BackendRuntime (RAII shutdown prevents leaked shells on assert failure).
    struct ShutdownGuard(BackendRuntime, std::path::PathBuf);
    impl Drop for ShutdownGuard {
        fn drop(&mut self) {
            let _ = self.0.terminals().shutdown();
            let _ = std::fs::remove_dir_all(&self.1);
        }
    }
    let profile = std::env::temp_dir().join(format!("sage-w21-term-{}", uuid::Uuid::new_v4()));
    let repo = profile.join("repo-0");
    std::fs::create_dir_all(&repo).unwrap();
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let _guard = ShutdownGuard(runtime.clone(), profile);
    let snap = runtime.create_project(&repo).unwrap();
    let project = snap.project.unwrap();
    let list_item = snap
        .projects
        .into_iter()
        .find(|p| p.id == project.id)
        .unwrap();

    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        s.window_mode = WorkbenchWindowMode::Agent;
        s.projects = vec![list_item];
        s.active_project = None;
        s.right_pane_open = true;
        s.right_pane_lens = RightPaneLens::Terminal;
        cx.notify();
    });
    let window = cx.add_window(|window, cx| {
        let dock = cx.new(|cx| TerminalDock::new(state.clone(), window, cx));
        gpui_component::Root::new(dock, window, cx)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);

    // Dark + Light render pass in projectless Agent mode: 0 shells, no startup focus steal,
    // and reopening (A1) in a projectless chat never focuses an empty shell-less terminal.
    for theme in [UiTheme::Dark, UiTheme::Light] {
        state.update(&mut vcx, |s, cx| {
            s.theme = theme;
            cx.notify();
        });
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    }
    assert_eq!(runtime.terminals().active_session_count().unwrap(), 0);
    assert!(
        vcx.update(|w, cx| w.focused(cx).is_none()),
        "must not steal focus at startup"
    );
    state.update(&mut vcx, |s, cx| {
        s.right_pane_open = false;
        cx.notify();
    });
    vcx.run_until_parked();
    state.update(&mut vcx, |s, cx| {
        s.right_pane_open = true;
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.update(|w, cx| w.focused(cx).is_none()),
        "A1: empty terminal must never take focus"
    );
    assert!(!vcx.update(|_, cx| PopoverDismissRegistry::dismiss_all(cx)));

    let wait_sessions =
        |vcx: &mut VisualTestContext, rt: &BackendRuntime, expected: usize, step: &str| {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                vcx.run_until_parked();
                vcx.update(|w, cx| w.draw(cx).clear(cx));
                let count = rt.terminals().active_session_count().unwrap();
                if count == expected {
                    return;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "{step}: expected {expected} shells, saw {count}"
                );
                std::thread::sleep(Duration::from_millis(25));
            }
        };

    // 3. Project switch spawns 1 real shell without stealing focus; reopen focuses it.
    state.update(&mut vcx, |s, cx| {
        s.active_project = Some(project.clone());
        cx.notify();
    });
    wait_sessions(&mut vcx, &runtime, 1, "step3-initial");
    assert!(
        vcx.update(|w, cx| w.focused(cx).is_none()),
        "project switch must not steal focus"
    );
    state.update(&mut vcx, |s, cx| {
        s.window_mode = WorkbenchWindowMode::Editor;
        s.terminal_open = false;
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.blur(cx);
        w.draw(cx).clear(cx);
    });
    state.update(&mut vcx, |s, cx| {
        s.terminal_open = true;
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.run_until_parked();
    assert!(
        vcx.update(|w, cx| w.focused(cx).is_some()),
        "reopening with a live shell must focus it"
    );

    // 3b. R3 (W21 P2/P3): key-less KeyDown propagates (fails on W20 which consumed it in
    //     on_key_down), then char-only / VK_PACKET / IME text routes through the registered
    //     EntityInputHandler to the real PTY as UTF-8 bytes.
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let propagate_probe = gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke {
            modifiers: gpui::Modifiers::none(),
            key: String::new(),
            key_char: Some("x".to_owned()),
        },
        is_held: false,
        prefer_character_input: false,
    });
    assert!(
        vcx.update(|w, cx| w.dispatch_event(propagate_probe, cx).propagate),
        "R3: key-less KeyDown must propagate to the platform input handler instead of being consumed"
    );
    let ime_out = repo.join("ime.txt");
    let expected_utf8 = "ok नमस्ते 🚀";
    #[cfg(windows)]
    let cmd = format!("[IO.File]::WriteAllText((Join-Path $PWD ime.txt),'{expected_utf8}')");
    #[cfg(not(windows))]
    let cmd = format!("printf '%s' '{expected_utf8}' > ime.txt");
    let char_only = gpui::Keystroke {
        modifiers: gpui::Modifiers::none(),
        key: String::new(),
        key_char: Some(cmd),
    };
    assert!(
        vcx.update(|w, cx| w.dispatch_keystroke(char_only, cx)),
        "char-only input must be handled by the terminal's registered EntityInputHandler"
    );
    vcx.update(|w, cx| w.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx));
    let ime_deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        vcx.run_until_parked();
        if let Ok(contents) = std::fs::read_to_string(&ime_out)
            && contents == expected_utf8
        {
            break;
        }
        assert!(
            std::time::Instant::now() < ime_deadline,
            "char-only UTF-8 command was not executed by PTY (got {:?})",
            std::fs::read_to_string(&ime_out)
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    // 4. R2 (T6): close the shell via its real close button (which hides the dock when the last
    //    tab closes), ensure hidden, then reopen via the real `toggle_terminal` action, wait past
    //    async PTY spawn window, and assert 0 shells & no focus.
    let close_pos = vcx
        .debug_bounds("term-tab-close-1")
        .expect("tab close button")
        .center();
    vcx.simulate_click(close_pos, gpui::Modifiers::none());
    wait_sessions(&mut vcx, &runtime, 0, "step4-close");
    if state.read_with(&vcx, |s, _| s.terminal_open) {
        state.update(&mut vcx, |s, cx| s.toggle_terminal(cx));
        vcx.run_until_parked();
    }
    assert!(
        state.read_with(&vcx, |s, _| !s.terminal_open),
        "dock must be hidden before testing reopen"
    );
    vcx.update(|w, cx| {
        w.blur(cx);
        w.draw(cx).clear(cx);
    });
    state.update(&mut vcx, |s, cx| s.toggle_terminal(cx));
    assert!(
        state.read_with(&vcx, |s, _| s.terminal_open),
        "toggle_terminal must reopen the dock"
    );
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("term-empty-state").is_some(),
        "V7: reopened closed terminal must stay in empty state with zero pending spawns"
    );
    assert_eq!(
        runtime.terminals().active_session_count().unwrap(),
        0,
        "must not respawn closed shell on real toggle_terminal hide->reopen"
    );
    assert!(
        vcx.update(|w, cx| w.focused(cx).is_none()),
        "empty reopened terminal must not steal focus"
    );

    // 5. T6 (Scratch after chat switch + R6 ended-shell reopen):
    //    Trigger a Scratch spawn and IMMEDIATELY switch away to `project` before the async PTY
    //    spawn lands so the completion runs while `project` is active; then switch back to
    //    `scratch_proj` and verify the tab is labelled "Scratch", exit that shell (`exit`), and
    //    reopen via `toggle_terminal` to prove an ended shell does NOT steal focus (R6).
    let scratch_dir = repo.parent().unwrap().join("scratch-ws");
    std::fs::create_dir_all(&scratch_dir).unwrap();
    let scratch_snap = runtime.create_project(&scratch_dir).unwrap();
    let scratch_proj = scratch_snap.project.unwrap();
    let scratch_item = scratch_snap
        .projects
        .into_iter()
        .find(|p| p.id == scratch_proj.id)
        .unwrap();
    state.update(&mut vcx, |s, cx| {
        s.unscoped_chats.push(scratch_item);
        s.active_project = Some(scratch_proj.clone());
        cx.notify();
    });
    // Kick off the observer/spawn for `scratch_proj`, then switch away before the async PTY
    // spawn lands so completion runs while `project` is active.
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert_eq!(
        runtime.terminals().active_session_count().unwrap(),
        0,
        "V7: switch away must occur before background Scratch PTY spawn completes"
    );
    state.update(&mut vcx, |s, cx| {
        s.active_project = Some(project.clone());
        cx.notify();
    });
    wait_sessions(&mut vcx, &runtime, 1, "step5-scratch");
    state.update(&mut vcx, |s, cx| {
        s.active_project = Some(scratch_proj);
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("term-tab-scratch-2").is_some(),
        "Scratch label must be derived from spawned tab's project_id even when spawn lands after switch"
    );
    // R6: focus the live Scratch shell via hide->reopen, send `exit`, wait for `[process exited]`,
    // then hide + reopen via `toggle_terminal` and prove an ended shell does NOT steal focus.
    state.update(&mut vcx, |s, cx| s.toggle_terminal(cx));
    vcx.run_until_parked();
    state.update(&mut vcx, |s, cx| s.toggle_terminal(cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.run_until_parked();
    let exit_cmd = gpui::Keystroke {
        modifiers: gpui::Modifiers::none(),
        key: String::new(),
        key_char: Some("exit".to_owned()),
    };
    assert!(vcx.update(|w, cx| w.dispatch_keystroke(exit_cmd, cx)));
    vcx.update(|w, cx| w.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx));
    let exit_deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        if vcx.debug_bounds("term-process-exited").is_some() {
            break;
        }
        assert!(
            std::time::Instant::now() < exit_deadline,
            "R6: expected Scratch shell to exit and display [process exited]"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    state.update(&mut vcx, |s, cx| s.toggle_terminal(cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.blur(cx);
        w.draw(cx).clear(cx);
    });
    state.update(&mut vcx, |s, cx| s.toggle_terminal(cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.update(|w, cx| w.focused(cx).is_none()),
        "R6: reopening a terminal over an exited shell must not steal focus"
    );
}
