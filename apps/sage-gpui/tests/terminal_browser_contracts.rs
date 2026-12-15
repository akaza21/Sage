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
    vcx.background_executor.allow_parking();

    let step = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    };
    let toggle_term = |vcx: &mut VisualTestContext| {
        state.update(vcx, |s, cx| s.toggle_terminal(cx));
        vcx.run_until_parked();
    };
    // Dark + Light render pass in projectless Agent mode: 0 shells, no startup focus steal,
    // and reopening (A1) in a projectless chat never focuses an empty shell-less terminal.
    for theme in [UiTheme::Dark, UiTheme::Light] {
        state.update(&mut vcx, |s, cx| {
            s.theme = theme;
            cx.notify();
        });
        step(&mut vcx);
    }
    assert_eq!(runtime.terminals().active_session_count().unwrap(), 0);
    assert!(
        vcx.update(|w, cx| w.focused(cx).is_none()),
        "must not steal focus at startup"
    );
    for open in [false, true] {
        state.update(&mut vcx, |s, cx| {
            s.right_pane_open = open;
            cx.notify();
        });
        step(&mut vcx);
    }
    assert!(
        vcx.update(|w, cx| w.focused(cx).is_none()),
        "A1: empty terminal must never take focus"
    );
    assert!(!vcx.update(|_, cx| PopoverDismissRegistry::dismiss_all(cx)));

    let wait_sessions =
        |vcx: &mut VisualTestContext, rt: &BackendRuntime, expected: usize, step_name: &str| {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                step(vcx);
                let count = rt.terminals().active_session_count().unwrap();
                if count == expected {
                    return;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "{step_name}: expected {expected} shells, saw {count}"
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
    step(&mut vcx);
    vcx.run_until_parked();
    assert!(
        vcx.update(|w, cx| w.focused(cx).is_some()),
        "reopening with a live shell must focus it"
    );

    // 3b. R3 (W21 P2/P3): key-less KeyDown propagates; char-only / VK_PACKET / IME text reaches PTY.
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let char_ks = |s: String| gpui::Keystroke {
        modifiers: gpui::Modifiers::none(),
        key: String::new(),
        key_char: Some(s),
    };
    let propagate_probe = gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
        keystroke: char_ks("x".to_owned()),
        is_held: false,
        prefer_character_input: false,
    });
    assert!(
        vcx.update(|w, cx| w.dispatch_event(propagate_probe, cx).propagate),
        "R3 propagate"
    );
    let ime_out = repo.join("ime.txt");
    let expected_utf8 = "ok नमस्ते 🚀";
    #[cfg(windows)]
    let cmd = format!("[IO.File]::WriteAllText((Join-Path $PWD ime.txt),'{expected_utf8}')");
    #[cfg(not(windows))]
    let cmd = format!("printf '%s' '{expected_utf8}' > ime.txt");
    assert!(
        vcx.update(|w, cx| w.dispatch_keystroke(char_ks(cmd), cx)),
        "char-only input handled"
    );
    vcx.update(|w, cx| w.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx));
    let ime_deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        vcx.run_until_parked();
        if std::fs::read_to_string(&ime_out).ok().as_deref() == Some(expected_utf8) {
            break;
        }
        assert!(
            std::time::Instant::now() < ime_deadline,
            "char-only UTF-8 command not executed"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    // 4. R2 (T6): close shell via close button -> hide -> reopen via real toggle_terminal -> 0 shells & no focus.
    let close_pos = vcx
        .debug_bounds("term-tab-close-1")
        .expect("tab close")
        .center();
    vcx.simulate_click(close_pos, gpui::Modifiers::none());
    wait_sessions(&mut vcx, &runtime, 0, "step4-close");
    if state.read_with(&vcx, |s, _| s.terminal_open) {
        toggle_term(&mut vcx);
    }
    assert!(state.read_with(&vcx, |s, _| !s.terminal_open));
    vcx.update(|w, cx| {
        w.blur(cx);
        w.draw(cx).clear(cx);
    });
    toggle_term(&mut vcx);
    assert!(state.read_with(&vcx, |s, _| s.terminal_open));
    step(&mut vcx);
    assert!(
        vcx.debug_bounds("term-empty-state").is_some(),
        "V7: stays in empty state"
    );
    assert_eq!(
        runtime.terminals().active_session_count().unwrap(),
        0,
        "must not respawn closed shell"
    );
    assert!(
        vcx.update(|w, cx| w.focused(cx).is_none()),
        "empty reopened terminal must not steal focus"
    );

    // 5. T6 (Scratch after chat switch + R6 ended-shell reopen).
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
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert_eq!(
        runtime.terminals().active_session_count().unwrap(),
        0,
        "V7: switch before spawn lands"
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
    step(&mut vcx);
    assert!(
        vcx.debug_bounds("term-tab-scratch-2").is_some(),
        "Scratch label derived from tab project_id"
    );
    toggle_term(&mut vcx);
    toggle_term(&mut vcx);
    step(&mut vcx);
    vcx.run_until_parked();
    assert!(vcx.update(|w, cx| w.dispatch_keystroke(char_ks("exit".to_owned()), cx)));
    vcx.update(|w, cx| w.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx));
    let exit_deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        step(&mut vcx);
        if vcx.debug_bounds("term-process-exited").is_some() {
            break;
        }
        assert!(
            std::time::Instant::now() < exit_deadline,
            "R6: expected Scratch shell to exit"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    toggle_term(&mut vcx);
    vcx.update(|w, cx| {
        w.blur(cx);
        w.draw(cx).clear(cx);
    });
    toggle_term(&mut vcx);
    step(&mut vcx);
    assert!(
        vcx.update(|w, cx| w.focused(cx).is_none()),
        "R6: exited shell must not steal focus"
    );
}

#[gpui::test]
fn b1_b2_multi_tab_browser_cap_sleep_restore_and_placeholder_contracts(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::{AppContext as _, VisualTestContext};
    use sage_gpui::agent::AgentView;
    use sage_gpui::browser::{
        BROWSER_URL_PLACEHOLDER, BrowserTabState, MAX_BROWSER_TABS_PER_PROJECT,
        detect_local_dev_servers, dev_server_probe_count, reset_dev_server_probe_cache,
    };
    use sage_gpui::runtime::BackendRuntime;
    use sage_gpui::state::{RightPaneLens, WorkbenchState};
    use sage_gpui::terminal::TerminalDock;
    use std::net::TcpListener;

    cx.update(gpui_component::init);
    reset_dev_server_probe_cache();
    let profile = std::env::temp_dir().join(format!("sage-b1b2-prof-{}", uuid::Uuid::new_v4()));
    let repo = std::env::temp_dir().join(format!("sage-b1b2-repo-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let proj = runtime
        .create_project(&repo)
        .expect("proj")
        .project
        .unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime));
    state.update(cx, |s, cx| {
        s.active_project = Some(proj);
        s.right_pane_open = true;
        s.right_pane_lens = RightPaneLens::NewTab;
        cx.notify();
    });
    let window = cx.add_window(|window, cx| {
        let dock = cx.new(|cx| TerminalDock::new(state.clone(), window, cx));
        let agent = cx.new(|cx| AgentView::new(state.clone(), dock, window, cx));
        gpui_component::Root::new(agent, window, cx)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.background_executor.allow_parking();
    let draw = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    };
    draw(&mut vcx);
    // R4: multiple New Tab renders do NOT re-run the dev-server probe.
    let probes_after_open = dev_server_probe_count();
    for _ in 0..4 {
        draw(&mut vcx);
    }
    assert_eq!(
        dev_server_probe_count(),
        probes_after_open,
        "R4: New Tab re-renders must not re-run dev-server probe"
    );

    // 1. Two clicks on "+" -> "Browser" create two distinct browser tabs with independent URLs.
    let tile_pos = vcx
        .debug_bounds("rp-nt-browser")
        .expect("Browser tile")
        .center();
    vcx.simulate_click(tile_pos, gpui::Modifiers::none());
    draw(&mut vcx);
    let tab1 = match state.read_with(&vcx, |s, _| s.right_pane_lens) {
        RightPaneLens::Browser(id) => id,
        other => panic!("B1: expected first Browser tab, got {other:?}"),
    };
    state.update(&mut vcx, |s, cx| {
        s.update_browser_tab_meta(
            tab1,
            Some("https://first.example/".into()),
            Some("First".into()),
            None,
            cx,
        );
    });
    let plus_pos = vcx
        .debug_bounds("rp-tab-new")
        .expect("+ new tab btn")
        .center();
    vcx.simulate_click(plus_pos, gpui::Modifiers::none());
    draw(&mut vcx);
    let tile_pos2 = vcx
        .debug_bounds("rp-nt-browser")
        .expect("Browser tile 2")
        .center();
    vcx.simulate_click(tile_pos2, gpui::Modifiers::none());
    draw(&mut vcx);
    let tab2 = match state.read_with(&vcx, |s, _| s.right_pane_lens) {
        RightPaneLens::Browser(id) => id,
        other => panic!("B1: expected second Browser tab, got {other:?}"),
    };
    assert_ne!(tab1, tab2, "B1: second Browser click must open a NEW tab");
    state.update(&mut vcx, |s, cx| {
        s.update_browser_tab_meta(
            tab2,
            Some("https://second.example/".into()),
            Some("Second".into()),
            None,
            cx,
        );
    });
    draw(&mut vcx);
    state.read_with(&vcx, |s, _| {
        assert_eq!(s.browser_tabs.len(), 2);
        assert_eq!(
            s.browser_tab_meta(tab1).and_then(|m| m.url.as_deref()),
            Some("https://first.example/")
        );
        assert_eq!(
            s.browser_tab_meta(tab2).and_then(|m| m.url.as_deref()),
            Some("https://second.example/")
        );
    });

    // 2. BP-0 d2: inactive tab 1 freezes after 2 s (preserving URL), and clicking tab 1 wakes it.
    vcx.background_executor
        .advance_clock(Duration::from_secs(3));
    draw(&mut vcx);
    state.read_with(&vcx, |s, _| {
        let m1 = s.browser_tab_meta(tab1).expect("tab1 meta");
        assert_eq!(
            m1.lifecycle_state,
            BrowserTabState::Frozen,
            "BP-0: hidden non-audible tab1 must freeze after 2s"
        );
        assert_eq!(m1.url.as_deref(), Some("https://first.example/"));
        let m2 = s.browser_tab_meta(tab2).expect("tab2 meta");
        assert_eq!(
            m2.lifecycle_state,
            BrowserTabState::Awake,
            "BP-0: visible tab2 must remain Awake"
        );
    });
    let tab1_sel: &'static str = Box::leak(format!("rp-tab-browser-{tab1}").into_boxed_str());
    let tab1_pos = vcx.debug_bounds(tab1_sel).expect("tab1 pill").center();
    vcx.simulate_click(tab1_pos, gpui::Modifiers::none());
    draw(&mut vcx);
    state.read_with(&vcx, |s, _| {
        assert_eq!(s.right_pane_lens, RightPaneLens::Browser(tab1));
        let m1 = s.browser_tab_meta(tab1).expect("tab1 meta after wake");
        assert_eq!(m1.lifecycle_state, BrowserTabState::Awake);
        assert_eq!(m1.url.as_deref(), Some("https://first.example/"));
    });

    // 3. Closing tab 1 leaves tab 2 open and active with its URL intact.
    let close1_sel: &'static str = Box::leak(format!("rp-tab-browser-{tab1}-x").into_boxed_str());
    let close1_pos = vcx
        .debug_bounds(close1_sel)
        .expect("tab1 close btn")
        .center();
    vcx.simulate_click(close1_pos, gpui::Modifiers::none());
    draw(&mut vcx);
    state.read_with(&vcx, |s, _| {
        assert_eq!(s.browser_tabs.len(), 1);
        assert_eq!(s.right_pane_lens, RightPaneLens::Browser(tab2));
    });

    // 4. BP-0 d1: NO 6-tab limit; 7th..100th tabs open cleanly, and 101st hits safety ceiling.
    for i in 0..(MAX_BROWSER_TABS_PER_PROJECT - 1) {
        let opened = state.update(&mut vcx, |s, cx| {
            s.open_new_browser_tab(Some(format!("https://tab{i}.example/")), cx)
        });
        assert!(opened.is_some(), "tab {i} within 100-tab ceiling must open");
    }
    assert_eq!(
        state.read_with(&vcx, |s, _| s.browser_tabs.len()),
        MAX_BROWSER_TABS_PER_PROJECT
    );
    let over_cap = state.update(&mut vcx, |s, cx| {
        s.open_new_browser_tab(Some("https://over.example/".into()), cx)
    });
    assert!(over_cap.is_none(), "101st tab must be refused by ceiling");
    state.read_with(&vcx, |s, _| {
        assert!(
            s.toasts.iter().any(|t| t.message.contains("100")),
            "refusing 101st tab must show ceiling toast"
        );
    });

    // 5. B2 + R4: URL placeholder + loopback IPv4 & IPv6 detection.
    assert_eq!(BROWSER_URL_PLACEHOLDER, "Search or enter URL");
    let v4 = TcpListener::bind("127.0.0.1:0").expect("bind ipv4");
    let v4_port = v4.local_addr().unwrap().port();
    let closed_l = TcpListener::bind("127.0.0.1:0").unwrap();
    let closed_port = closed_l.local_addr().unwrap().port();
    drop(closed_l);
    assert_eq!(
        detect_local_dev_servers(&[v4_port, closed_port]),
        vec![v4_port]
    );
    if let Ok(v6) = TcpListener::bind("[::1]:0") {
        let v6_port = v6.local_addr().unwrap().port();
        assert_eq!(
            detect_local_dev_servers(&[v6_port]),
            vec![v6_port],
            "R4: probe must detect IPv6 ::1 dev servers (e.g. Vite)"
        );
    }
    drop(v4);

    let _ = std::fs::remove_dir_all(&profile);
    let _ = std::fs::remove_dir_all(&repo);
}
