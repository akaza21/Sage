//! Black-box contract tests for Wave 9 Lane 4 (`w9-terminal-browser`):
//! 1. S-58 / N1: switching active projects preserves running terminals in Project A without
//!    killing them, filters visible tabs per project, reaps only removed/reloaded projects,
//!    and enforces hard caps (4 per project, 8 global).
//! 2. S-58 / N1 spawn race: closing a pending tab or removing/reloading its project before
//!    an in-flight spawn completes returns `Terminate` (zero dead tab, zero orphan shell).
//! 3. W1/W7: headless Chromium launch args use anonymous pipe transport (`--remote-debugging-pipe`)
//!    with zero TCP debug flags, password manager/autofill disabled, and single-owner lifecycle.

use std::path::Path;
use std::time::Duration;

use sage_gpui::browser::build_chromium_launch_args_for_mode;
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
            host_id: sage_host_protocol::id::HostId::Local,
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
fn browser_chromium_launch_args_pipe_hardening() {
    let profile = Path::new("/tmp/sage-cdp-contract-test");
    let args = build_chromium_launch_args_for_mode(profile, 1280, 800, None);

    assert!(
        args.iter().any(|a| a == "--remote-debugging-pipe"),
        "W1: must use anonymous OS pipe transport: {args:?}"
    );
    assert!(
        args.iter().any(|a| a.starts_with("--disable-features=")
            && a.contains("PasswordManager")
            && a.contains("AutofillServerCommunication")),
        "W1: must disable Chromium password manager and autofill: {args:?}"
    );
    for forbidden in [
        "--remote-debugging-port",
        "--remote-debugging-address",
        "--remote-allow-origins",
        "0.0.0.0",
    ] {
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
            let _ = self.0.engine().terminals().shutdown();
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
        s.window_mode = sage_domain::chat::WorkbenchWindowMode::Agent;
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
    assert_eq!(
        runtime.engine().terminals().active_session_count().unwrap(),
        0
    );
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

    let wait_sessions = |vcx: &mut VisualTestContext,
                         rt: &BackendRuntime,
                         expected: usize,
                         attached_selector: Option<&'static str>,
                         step_name: &str| {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            step(vcx);
            let count = rt.engine().terminals().active_session_count().unwrap();
            let attached = attached_selector.is_none_or(|sel| vcx.debug_bounds(sel).is_some());
            if count == expected && attached {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{step_name}: expected {expected} shells (attached={attached}), saw {count}"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    };

    // 3. Project switch spawns 1 real shell without stealing focus; reopen focuses it.
    state.update(&mut vcx, |s, cx| {
        s.active_project = Some(project.clone());
        cx.notify();
    });
    wait_sessions(&mut vcx, &runtime, 1, None, "step3-initial");
    assert!(
        vcx.update(|w, cx| w.focused(cx).is_none()),
        "project switch must not steal focus"
    );
    state.update(&mut vcx, |s, cx| {
        s.window_mode = WorkbenchWindowMode::Editor;
        s.terminal_open = false;
        cx.notify();
    });
    wait_sessions(
        &mut vcx,
        &runtime,
        1,
        Some("term-tab-close-1"),
        "step3-attached",
    );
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
    wait_sessions(&mut vcx, &runtime, 0, None, "step4-close");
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
        runtime.engine().terminals().active_session_count().unwrap(),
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
    assert!(
        vcx.debug_bounds("term-starting-state").is_some(),
        "V7: switch before spawn lands"
    );
    state.update(&mut vcx, |s, cx| {
        s.active_project = Some(project.clone());
        cx.notify();
    });
    wait_sessions(&mut vcx, &runtime, 1, None, "step5-scratch");
    state.update(&mut vcx, |s, cx| {
        s.active_project = Some(scratch_proj);
        cx.notify();
    });
    wait_sessions(
        &mut vcx,
        &runtime,
        1,
        Some("term-tab-close-2"),
        "step5-scratch-attached",
    );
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
        detect_local_dev_servers,
    };
    use sage_gpui::runtime::BackendRuntime;
    use sage_gpui::state::{RightPaneLens, WorkbenchState};
    use sage_gpui::terminal::TerminalDock;
    use std::net::TcpListener;

    cx.update(gpui_component::init);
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
    state.update(cx, |s, _| {
        s.window_mode = sage_domain::chat::WorkbenchWindowMode::Agent
    });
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
        s.apply_browser_tab_patch(
            tab1,
            sage_gpui::state::BrowserTabMetaPatch {
                url: Some("https://first.example/".into()),
                title: Some("First".into()),
                ..Default::default()
            },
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
        s.apply_browser_tab_patch(
            tab2,
            sage_gpui::state::BrowserTabMetaPatch {
                url: Some("https://second.example/".into()),
                title: Some("Second".into()),
                ..Default::default()
            },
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
    assert_eq!(tab1, 1);
    let tab1_pos = vcx
        .debug_bounds("rp-tab-browser-1")
        .expect("tab1 pill")
        .center();
    vcx.simulate_click(tab1_pos, gpui::Modifiers::none());
    draw(&mut vcx);
    state.read_with(&vcx, |s, _| {
        assert_eq!(s.right_pane_lens, RightPaneLens::Browser(tab1));
        let m1 = s.browser_tab_meta(tab1).expect("tab1 meta after wake");
        assert_eq!(m1.lifecycle_state, BrowserTabState::Awake);
        assert_eq!(m1.url.as_deref(), Some("https://first.example/"));
    });

    // 3. Closing tab 1 leaves tab 2 open and active with its URL intact (P2-8 restored assertion).
    let close1_pos = vcx
        .debug_bounds("rp-tab-browser-1-x")
        .expect("tab1 close btn")
        .center();
    vcx.simulate_click(close1_pos, gpui::Modifiers::none());
    draw(&mut vcx);
    state.read_with(&vcx, |s, _| {
        assert_eq!(s.browser_tabs.len(), 1);
        assert_eq!(s.right_pane_lens, RightPaneLens::Browser(tab2));
        assert_eq!(
            s.browser_tab_meta(tab2).and_then(|m| m.url.as_deref()),
            Some("https://second.example/"),
            "P2-8: closing tab 1 must keep tab 2 URL intact"
        );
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

#[gpui::test]
fn w48_b1_address_bar_sync_select_all_ll8_padlock_and_ll2_title_carryover(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::{AppContext as _, Modifiers, VisualTestContext};
    use sage_gpui::browser::BrowserPane;
    use sage_gpui::runtime::BackendRuntime;
    use sage_gpui::state::WorkbenchState;

    // Real BrowserPane navigation spawns the `sage-browser-cdp` OS thread whose outbox wakes GPUI.
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let base = std::env::temp_dir().join(format!("sage-w48-b1-{}", uuid::Uuid::new_v4()));
    let profile = base.join("profile");
    std::fs::create_dir_all(&profile).unwrap();
    let rt = BackendRuntime::open_in(profile).expect("open runtime");
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, _| {
        s.window_mode = sage_domain::chat::WorkbenchWindowMode::Agent
    });
    let tab_id = state.update(cx, |s, cx| s.open_new_browser_tab(None, cx).unwrap());
    let mut bp_slot = None;
    let win = cx.add_window(|window, cx| {
        let bp = cx.new(|cx| BrowserPane::new_for_tab(state.clone(), tab_id, window, cx));
        bp_slot = Some(bp.clone());
        gpui_component::Root::new(bp, window, cx)
    });
    let bp = bp_slot.unwrap();
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    let draw = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    };

    // W52-P1-1: Enter in the New Tab search box with no history dropdown must submit ONLY the
    // NTP query without also submitting the empty address bar (no "Enter a URL or search query." toast).
    draw(&mut vcx);
    let ntp_box = vcx
        .debug_bounds("browser-ntp-search")
        .expect("NTP search box mounted on idle tab");
    vcx.simulate_click(ntp_box.center(), Modifiers::none());
    vcx.simulate_input("rust lifetimes");
    vcx.simulate_keystrokes("enter");
    draw(&mut vcx);
    let ntp_url = bp.read_with(&vcx, |b, _| b.current_url().map(str::to_owned));
    assert!(
        ntp_url
            .as_deref()
            .is_some_and(|u| u.contains("rust") && u.contains("lifetimes")),
        "W52-P1-1: NTP Enter must navigate to the search query; got {ntp_url:?}"
    );
    assert!(
        state.read_with(&vcx, |s, _| s.toasts.is_empty()),
        "W52-P1-1: NTP Enter must not also submit the empty address bar and emit an error toast"
    );

    // LL8: unfocused HTTPS page hides padlock; focusing bar reveals site-info icon; HTTP always shows warning.
    bp.update_in(&mut vcx, |b, w, cx| {
        b.load_url("https://example.com/deep/path".into(), w, cx);
    });
    draw(&mut vcx);
    vcx.simulate_keystrokes("escape");
    draw(&mut vcx);
    assert!(
        vcx.debug_bounds("browser-url-security").is_none(),
        "LL8: unfocused HTTPS address bar must hide padlock at rest"
    );
    let pill = vcx
        .debug_bounds("browser-url-host-pill")
        .expect("host pill visible at rest");

    // LL1 (P3-1): clicking the unfocused host pill focuses & selects all; typing replaces the URL.
    // Note: VisualTestContext flushes draws between events, so 0s/0.4s/1.2s real-app timing is
    // checked live.
    vcx.simulate_click(pill.center(), Modifiers::none());
    vcx.simulate_input("file:///C:/ll1-replaced");
    vcx.simulate_keystrokes("enter");
    draw(&mut vcx);
    assert!(
        state.read_with(&vcx, |s, _| {
            s.toasts
                .last()
                .is_some_and(|t| t.message.contains("Local files"))
        }),
        "LL1: immediate typing after click must replace full URL (not append to https://example.com/...)"
    );
    assert!(
        vcx.debug_bounds("browser-url-padlock").is_none(),
        "New Live P3: refused/dirty URL draft must not show the HTTPS padlock"
    );

    // W53-P3-6: clicking the security icon on a loaded HTTPS page while a dirty/refused draft is
    // typed must STILL describe the committed HTTPS page (padlock inside `browser-site-info`),
    // never "New tab" with a globe. Also blurs the bar for the PP3 check below.
    let sec_blur = vcx
        .debug_bounds("browser-url-security")
        .expect("security icon to open site info / blur url bar")
        .center();
    vcx.simulate_click(sec_blur, Modifiers::none());
    draw(&mut vcx);
    let site_info = vcx
        .debug_bounds("browser-site-info")
        .expect("W53-P3-6: site-info popover opens on security icon click");
    let popover_lock = vcx
        .debug_bounds("browser-url-padlock")
        .expect("W53-P3-6: site-info popover must show HTTPS padlock for committed HTTPS page even with dirty draft");
    assert!(
        popover_lock.origin.y >= site_info.origin.y,
        "W53-P3-6: HTTPS padlock must belong to site-info popover, not toolbar"
    );
    // Close site-info popover before testing PP3 click-to-select-all on the refused bar.
    vcx.simulate_keystrokes("escape");
    draw(&mut vcx);
    let bar_after_refusal = vcx
        .debug_bounds("browser-url-bar")
        .expect("url bar after refusal blur");
    vcx.simulate_click(bar_after_refusal.center(), Modifiers::none());
    vcx.simulate_input("https://pp3-replaced.example/");
    vcx.simulate_keystrokes("enter");
    draw(&mut vcx);
    assert_eq!(
        bp.read_with(&vcx, |b, _| b.current_url().map(str::to_owned))
            .as_deref(),
        Some("https://pp3-replaced.example/"),
        "PP3: clicking unfocused bar after rejected URL must select all so typing replaces it"
    );
    bp.update_in(&mut vcx, |b, w, cx| {
        b.load_url("https://example.com/deep/path".into(), w, cx);
    });
    draw(&mut vcx);
    vcx.simulate_keystrokes("escape");
    draw(&mut vcx);
    assert!(
        vcx.debug_bounds("browser-url-security").is_none(),
        "LL8: unfocused HTTPS bar must hide padlock again after blur"
    );

    // LL1 + LL8: 1st click focuses & reveals security icon; 2nd click while already focused places caret
    // (does not wipe the URL on subsequent typing).
    let pill2 = vcx
        .debug_bounds("browser-url-host-pill")
        .expect("host pill restored");
    vcx.simulate_click(pill2.center(), Modifiers::none());
    draw(&mut vcx);
    assert!(
        vcx.debug_bounds("browser-url-security").is_some()
            && vcx.debug_bounds("browser-url-padlock").is_some(),
        "LL8: focused clean HTTPS address bar must show site-info padlock"
    );
    let bar_b = vcx.debug_bounds("browser-url-bar").expect("url bar bounds");
    vcx.simulate_click(bar_b.center(), Modifiers::none());
    vcx.simulate_input("Q");
    vcx.simulate_keystrokes("enter");
    draw(&mut vcx);
    let url_after_caret_edit = bp.read_with(&vcx, |b, _| b.current_url().map(str::to_owned));
    assert!(
        url_after_caret_edit
            .as_deref()
            .is_some_and(|u| u.contains("example.com") && u.contains('Q')),
        "LL1: 2nd click on focused bar must place caret instead of replacing URL; got {url_after_caret_edit:?}"
    );
    bp.update_in(&mut vcx, |b, w, cx| {
        b.load_url("http://example.com/".into(), w, cx);
    });
    draw(&mut vcx);
    vcx.simulate_keystrokes("escape");
    draw(&mut vcx);
    assert!(
        vcx.debug_bounds("browser-url-security").is_some(),
        "LL8: insecure HTTP must keep warning indicator visible at rest"
    );

    // W50-P2-4: history URL redaction strips code/key/OAuth segments (including otp_code &
    // x-api-key) while keeping explicit benign allow-listed keys (country_code, sort_key).
    assert_eq!(
        sage_gpui::browser::sanitize_history_url(
            "https://app.example/cb?state=oauth123&nonce=xyz&country_code=US&sort_key=asc&code=sec&otp_code=123456&x-api-key=secret"
        )
        .as_deref(),
        Some("https://app.example/cb?country_code=US&sort_key=asc")
    );

    // LL2 (W51-P3-9): navigating from a titled page to a title-less URL stores title == None
    // in browsing history (no title carry-over across documents).
    {
        let hist = rt.browsing_history();
        let mut nav = sage_browser::TabNavigation::new(false);
        assert!(nav.start(1));
        nav.finish("browser-ll2", 1, Some("https://example.com/article"), &hist);
        nav.set_document_title(
            "browser-ll2",
            "https://example.com/article",
            "Article Title",
            &hist,
        );
        assert!(nav.start(2));
        nav.finish(
            "browser-ll2",
            2,
            Some("https://example.com/raw.json"),
            &hist,
        );
        let rows = hist.page(String::new(), None, 8).unwrap().visits;
        let json_row = rows
            .iter()
            .find(|r| r.url == "https://example.com/raw.json")
            .expect("LL2: title-less URL recorded in history");
        assert_eq!(
            json_row.title, None,
            "LL2: title-less document must record title == None in history"
        );
    }

    // W51-P3-3 & W53-P3-1: atomic SQLite toggle_pinned_app serializes concurrent toggles with
    // UNIQUE (project, url), bumps revision after commit, and per-pane revision gates never starve
    // a newly opened second tab's initial refresh.
    {
        let rt_a = rt.clone();
        let rt_b = rt.clone();
        let h1 = std::thread::spawn(move || {
            rt_a.toggle_pinned_app("Docs", "https://docs.rs/guide", Some("proj-1"))
        });
        let h2 = std::thread::spawn(move || {
            rt_b.toggle_pinned_app("Docs", "https://docs.rs/guide", Some("proj-1"))
        });
        let (p1, r1, _) = h1.join().unwrap().expect("toggle 1");
        let (p2, r2, _) = h2.join().unwrap().expect("toggle 2");
        assert_ne!(
            p1, p2,
            "W51-P3-3: two concurrent toggles must pin then unpin cleanly"
        );
        assert_ne!(r1, r2, "W53-P3-1: committed writes advance store rev");
        assert!(
            rt.pinned_apps(Some("proj-1"))
                .expect("list pinned")
                .1
                .is_empty(),
            "W51-P3-3: zero duplicate rows after concurrent pin+unpin"
        );
        let (pinned, _, list) = rt
            .toggle_pinned_app("Docs", "https://docs.rs/guide", Some("proj-1"))
            .unwrap();
        assert!(pinned && list.len() == 1);
        // W55-P3-7 / W56-P3-18: global (project-less) pin toggle + truly concurrent Pane B:
        // mount AND draw Pane B BEFORE Pane A clicks Save so both panes are live concurrently.
        let (gp, _, glist) = rt
            .toggle_pinned_app("Global", "https://global.example/", None)
            .unwrap();
        assert!(gp && glist.len() == 1);
        let win2 = cx.add_window(|w, cx| {
            let p2 = cx.new(|cx| BrowserPane::new_for_tab(state.clone(), 45, w, cx));
            gpui_component::Root::new(p2, w, cx)
        });
        let mut vcx2 = VisualTestContext::from_window(win2.into(), cx);
        vcx2.run_until_parked();
        vcx2.update(|w, cx| w.draw(cx).clear(cx));
        // W54-P3-8: drive pinning through the real browser menu -> Pin web app -> Save UI
        // while Pane B is already mounted and rendered.
        state.update(&mut vcx, |s, _| s.toasts.clear());
        let menu_pt = vcx
            .debug_bounds("browser-menu-trigger")
            .expect("W54-P3-8: browser menu trigger")
            .center();
        vcx.simulate_click(menu_pt, Modifiers::none());
        draw(&mut vcx);
        let pin_row = vcx
            .debug_bounds("browser-menu-pin")
            .expect("W54-P3-8: Pin web app menu row")
            .center();
        vcx.simulate_click(pin_row, Modifiers::none());
        draw(&mut vcx);
        let save_btn = vcx
            .debug_bounds("browser-save-pin")
            .expect("W54-P3-8: Save pin button")
            .center();
        vcx.simulate_click(save_btn, Modifiers::none());
        let pin_dl = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < pin_dl {
            vcx.run_until_parked();
            vcx2.run_until_parked();
            if state.read_with(&vcx, |s, _| {
                s.toasts
                    .iter()
                    .any(|t| t.message == "Pinned web app saved.")
            }) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            state.read_with(&vcx, |s, _| {
                s.toasts
                    .iter()
                    .any(|t| t.message == "Pinned web app saved.")
            }),
            "W54-P3-8: saving pinned app via UI must emit success toast"
        );
        let b_dl = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < b_dl {
            vcx2.run_until_parked();
            vcx2.update(|w, cx| w.draw(cx).clear(cx));
            if vcx2.debug_bounds("browser-ntp-pinned").is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            vcx2.debug_bounds("browser-ntp-pinned").is_some(),
            "W53-P3-1/W55-P3-7: concurrently-mounted Pane B must refresh and show browser-ntp-pinned"
        );
        // W55-P3-3 / W56-P2-4: toast stack must clear toolbar/tab strip (`top >= 120`), composer
        // send button (`bottom <= win_h - 140`), left sidebar, browser-downloads-popover, AND
        // browser-find-bar (non-vacuous `.expect(...)` checks at both 946x720 and 1400x900).
        let intersects = |a: gpui::Bounds<gpui::Pixels>, b: gpui::Bounds<gpui::Pixels>| {
            let (ax1, ay1) = (f32::from(a.origin.x), f32::from(a.origin.y));
            let (ax2, ay2) = (
                ax1 + f32::from(a.size.width),
                ay1 + f32::from(a.size.height),
            );
            let (bx1, by1) = (f32::from(b.origin.x), f32::from(b.origin.y));
            let (bx2, by2) = (
                bx1 + f32::from(b.size.width),
                by1 + f32::from(b.size.height),
            );
            ax1 < bx2 && ax2 > bx1 && ay1 < by2 && ay2 > by1
        };
        let win_shell = cx.add_window(|w, cx| {
            let view = cx.new(|cx| sage_gpui::shell::WorkbenchView::new(state.clone(), w, cx));
            gpui_component::Root::new(view, w, cx)
        });
        let wh: gpui::AnyWindowHandle = win_shell.into();
        let mut vcx_shell = VisualTestContext::from_window(wh, cx);
        state.update(&mut vcx_shell, |s, cx| {
            s.open_new_browser_tab(None, cx);
            s.set_right_pane(true, false, cx);
        });
        for (win_w, win_h) in [(946.0_f32, 720.0_f32), (1400.0_f32, 900.0_f32)] {
            vcx_shell.simulate_window_resize(wh, gpui::size(gpui::px(win_w), gpui::px(win_h)));
            vcx_shell.run_until_parked();
            vcx_shell.update(|w, cx| w.draw(cx).clear(cx));
            let tb = vcx_shell
                .debug_bounds("workbench-toast-stack")
                .expect("W55-P3-3: workbench-toast-stack visible while toast is active");
            let top = f32::from(tb.origin.y);
            let bottom = top + f32::from(tb.size.height);
            assert!(
                top >= 120.0 && bottom <= win_h - 140.0,
                "W56-P2-4 ({win_w}x{win_h}): toast must clear toolbar & composer/dock (top={top}, bottom={bottom})"
            );
            // Toast sits on right side, clear of the left sidebar footer (`x >= 300`).
            assert!(
                f32::from(tb.origin.x) >= 300.0,
                "W56-P2-4 ({win_w}x{win_h}): toast must stay clear of left sidebar (x={})",
                f32::from(tb.origin.x)
            );
            // Non-vacuous Downloads popover overlap check: open via ⋯ -> Downloads, expect bounds.
            let menu_pt = vcx_shell
                .debug_bounds("browser-menu-trigger")
                .expect("W56-P2-4: browser-menu-trigger mounted")
                .center();
            vcx_shell.simulate_click(menu_pt, Modifiers::none());
            vcx_shell.run_until_parked();
            vcx_shell.update(|w, cx| w.draw(cx).clear(cx));
            let dl_pt = vcx_shell
                .debug_bounds("browser-menu-downloads")
                .expect("W56-P2-4: browser-menu-downloads row visible")
                .center();
            vcx_shell.simulate_click(dl_pt, Modifiers::none());
            vcx_shell.run_until_parked();
            vcx_shell.update(|w, cx| w.draw(cx).clear(cx));
            let dp = vcx_shell
                .debug_bounds("browser-downloads-popover")
                .expect("W56-P2-4: browser-downloads-popover must open");
            assert!(
                !intersects(tb, dp),
                "W56-P2-4 ({win_w}x{win_h}): toast {tb:?} must not overlap downloads popover {dp:?}"
            );
            // Close downloads popover via Esc, then open Find bar via ⋯ -> Find in page.
            vcx_shell.simulate_keystrokes("escape");
            vcx_shell.run_until_parked();
            vcx_shell.update(|w, cx| w.draw(cx).clear(cx));
            let menu_pt2 = vcx_shell
                .debug_bounds("browser-menu-trigger")
                .expect("W56-P2-4: browser-menu-trigger mounted")
                .center();
            vcx_shell.simulate_click(menu_pt2, Modifiers::none());
            vcx_shell.run_until_parked();
            vcx_shell.update(|w, cx| w.draw(cx).clear(cx));
            let find_pt = vcx_shell
                .debug_bounds("browser-menu-find")
                .expect("W56-P2-4: browser-menu-find row visible")
                .center();
            vcx_shell.simulate_click(find_pt, Modifiers::none());
            vcx_shell.run_until_parked();
            vcx_shell.update(|w, cx| w.draw(cx).clear(cx));
            let fb = vcx_shell
                .debug_bounds("browser-find-bar")
                .expect("W56-P2-4: browser-find-bar must open");
            assert!(
                !intersects(tb, fb),
                "W56-P2-4 ({win_w}x{win_h}): toast {tb:?} must not overlap browser-find-bar {fb:?}"
            );
            vcx_shell.simulate_keystrokes("escape");
            vcx_shell.run_until_parked();
            vcx_shell.update(|w, cx| w.draw(cx).clear(cx));
            // S-029: `+` new-tab button sits outside scrollable tab strip and stays reachable.
            assert!(
                vcx_shell.debug_bounds("rp-tab-new").is_some()
                    && vcx_shell.debug_bounds("rp-tab-strip-scroll").is_some(),
                "S-029 ({win_w}x{win_h}): scrollable tab strip and pinned + must render"
            );
        }
    }

    // W50-P2-5 / W52-P2-3 / W54-P2-4: deterministic barrier-gated cancel works identically on
    // single-drive and Linux CI machines (zero cross-volume assumption, zero busy-spin) for both
    // missing destination folders and valid existing folders.
    let staging_dir =
        std::env::temp_dir().join(format!("sage-downloads-staging-{}", std::process::id()));
    std::fs::create_dir_all(&staging_dir).unwrap();
    for missing_dest in [true, false] {
        let dl_guid = format!("w55-cancel-{missing_dest}-{}", uuid::Uuid::new_v4());
        let staged_file = staging_dir.join(&dl_guid);
        std::fs::write(&staged_file, vec![b'x'; 256]).unwrap();
        let dest_dir = base.join(format!("downloads-out-{missing_dest}"));
        std::fs::create_dir_all(&dest_dir).unwrap();
        let dest_file = dest_dir.join("archive.zip");
        assert!(sage_gpui::browser::handle_cdp_download_event(
            &serde_json::json!({
                "method": "Browser.downloadWillBegin",
                "params": {
                    "guid": dl_guid,
                    "url": "https://example.com/archive.zip",
                    "suggestedFilename": "archive.zip",
                    "frameId": "w55-frame"
                }
            })
        ));
        let dl_id = sage_gpui::browser::browser_downloads_snapshot()
            .into_iter()
            .find(|r| {
                r.file_name == "archive.zip"
                    && r.state == sage_gpui::browser::DownloadRowState::InProgress
            })
            .expect("download entry created")
            .id;
        let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
        let gate_worker = std::sync::Arc::clone(&gate);
        assert!(sage_browser::submit_download(move || {
            gate_worker.wait();
        }));
        sage_gpui::browser::complete_save_as_download(dl_id, &dest_file)
            .expect("queue Save As publish job");
        let _ = sage_gpui::browser::take_download_toasts();
        if missing_dest {
            std::fs::remove_dir(&dest_dir).unwrap();
        }
        assert!(sage_gpui::browser::cancel_download(dl_id));
        gate.wait();
        let (done_tx, done_rx) = std::sync::mpsc::sync_channel(1);
        assert!(sage_browser::submit_download(move || {
            let _ = done_tx.send(());
        }));
        done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("publish worker drained");
        let canceled_row = sage_gpui::browser::browser_downloads_snapshot()
            .into_iter()
            .find(|r| r.id == dl_id)
            .expect("canceled download snapshot present");
        assert_eq!(
            canceled_row.state,
            sage_gpui::browser::DownloadRowState::Canceled
        );
        assert_eq!(canceled_row.error, None);
        assert!(
            sage_gpui::browser::take_download_toasts()
                .into_iter()
                .all(|(_, is_err)| !is_err),
            "W54-P2-4 (missing_dest={missing_dest}): canceled download must emit zero error toasts"
        );
        assert!(
            !dest_file.exists(),
            "W54-P2-4 (missing_dest={missing_dest}): canceled publish must not create destination file"
        );
        let _ = sage_gpui::browser::remove_download(dl_id);
        let _ = std::fs::remove_file(&staged_file);
    }

    let _ = std::fs::remove_dir_all(&base);
}

/// W56-P2-5 / W57-P2-6(a): with a live shell focused, Ctrl+W is consumed by the Terminal and
/// written to the PTY as `\x17` (delete-word); the Workbench `CloseEditorTab` binding never
/// fires. The same chord still closes the Editor tab when the Terminal is not focused.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn w57_ctrl_w_in_focused_terminal_writes_delete_word_without_closing_editor_tab(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::{
        AppContext as _, FocusHandle, IntoElement, ParentElement as _, Render, Styled as _,
    };
    use gpui::{InteractiveElement as _, VisualTestContext};
    use sage_domain::chat::WorkbenchWindowMode;
    use sage_gpui::runtime::BackendRuntime;
    use sage_gpui::shell::{CloseEditorTab, register_keybindings};
    use sage_gpui::state::WorkbenchState;
    use sage_gpui::terminal::{TerminalDock, vt_keys::encode_keystroke};
    use std::{cell::Cell, rc::Rc};

    struct EditorRoot {
        dock: gpui::Entity<TerminalDock>,
        focus: FocusHandle,
        closed: Rc<Cell<u32>>,
    }
    impl Render for EditorRoot {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            let closed = Rc::clone(&self.closed);
            gpui::div()
                .key_context("Workbench")
                .track_focus(&self.focus)
                .size_full()
                .on_action(move |_: &CloseEditorTab, _, _| closed.set(closed.get() + 1))
                .child(self.dock.clone())
        }
    }
    struct ShutdownGuard(BackendRuntime, std::path::PathBuf);
    impl Drop for ShutdownGuard {
        fn drop(&mut self) {
            let _ = self.0.engine().terminals().shutdown();
            let _ = std::fs::remove_dir_all(&self.1);
        }
    }

    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        register_keybindings(cx);
    });
    let ctrl_w = gpui::Keystroke::parse("ctrl-w").unwrap();
    assert_eq!(encode_keystroke(&ctrl_w), Some(vec![0x17]));

    let profile = std::env::temp_dir().join(format!("sage-w57-ctrlw-{}", uuid::Uuid::new_v4()));
    let repos = ["repo-0", "repo-1"].map(|name| profile.join(name));
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let _guard = ShutdownGuard(runtime.clone(), profile);
    let projects = repos.map(|repo| {
        std::fs::create_dir_all(&repo).unwrap();
        runtime.create_project(&repo).unwrap().project.unwrap()
    });
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        s.window_mode = WorkbenchWindowMode::Editor;
        s.terminal_open = false;
        cx.notify();
    });
    let closed = Rc::new(Cell::new(0));
    let (root_closed, mut root_focus) = (Rc::clone(&closed), None);
    let window = cx.add_window(|window, cx| {
        let dock = cx.new(|cx| TerminalDock::new(state.clone(), window, cx));
        let focus = cx.focus_handle();
        root_focus = Some(focus.clone());
        let root = cx.new(|_| EditorRoot {
            dock,
            focus,
            closed: root_closed,
        });
        gpui_component::Root::new(root, window, cx)
    });
    let root_focus = root_focus.unwrap();
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.background_executor.allow_parking();

    vcx.update(|w, cx| root_focus.focus(w, cx));
    vcx.update(|w, cx| w.dispatch_keystroke(ctrl_w.clone(), cx));
    assert_eq!(
        closed.get(),
        1,
        "Ctrl+W outside the Terminal closes the Editor tab"
    );

    let show = |vcx: &mut VisualTestContext, open: bool| {
        state.update(vcx, |s, cx| {
            s.terminal_open = open;
            cx.notify();
        });
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    };
    let moved_on =
        |vcx: &mut VisualTestContext| vcx.update(|w, cx| w.focused(cx) == Some(root_focus.clone()));
    for (project, reopened) in projects.into_iter().zip([false, true]) {
        show(&mut vcx, false);
        state.update(&mut vcx, |s, cx| {
            s.active_project = Some(project);
            cx.notify();
        });
        show(&mut vcx, true);
        if reopened {
            show(&mut vcx, false);
            show(&mut vcx, true);
        }
        assert!(
            !moved_on(&mut vcx),
            "the Terminal takes focus while its shell starts (reopened: {reopened})"
        );
        vcx.update(|w, cx| root_focus.focus(w, cx));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while runtime.engine().terminals().active_session_count().unwrap()
            != 1 + usize::from(reopened)
            || vcx.debug_bounds("term-starting-state").is_some()
        {
            assert!(std::time::Instant::now() < deadline, "shell never spawned");
            vcx.run_until_parked();
            vcx.update(|w, cx| w.draw(cx).clear(cx));
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            moved_on(&mut vcx),
            "a shell that is ready leaves the focus where the person moved it (reopened: {reopened})"
        );
    }
    show(&mut vcx, false);
    show(&mut vcx, true);
    assert!(!moved_on(&mut vcx), "live shell takes focus");
    assert!(
        vcx.update(|w, cx| w.dispatch_keystroke(ctrl_w, cx)),
        "the focused Terminal consumes Ctrl+W and writes \\x17 to its PTY"
    );
    vcx.run_until_parked();
    assert_eq!(
        closed.get(),
        1,
        "Ctrl+W in the Terminal never closes the Editor tab"
    );
}

/// O-1: the New tab "Open" tiles form an equal-column grid at every pane width — five
/// across when they fit, otherwise balanced 3 + 2 or 2 + 2 + 1 rows — so `Artifacts` never
/// stretches across a row on its own.
#[gpui::test]
fn o1_new_tab_open_tiles_stay_uniform_when_the_pane_narrows(cx: &mut gpui::TestAppContext) {
    use gpui::{AppContext as _, VisualTestContext};
    use sage_gpui::agent::AgentView;
    use sage_gpui::runtime::BackendRuntime;
    use sage_gpui::state::{RightPaneLens, WorkbenchState};
    use sage_gpui::terminal::TerminalDock;

    cx.update(gpui_component::init);
    let profile = std::env::temp_dir().join(format!("sage-o1-tiles-{}", uuid::Uuid::new_v4()));
    let repo = profile.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let project = runtime.create_project(&repo).unwrap().project.unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime));
    state.update(cx, |s, _| {
        s.window_mode = sage_domain::chat::WorkbenchWindowMode::Agent
    });
    state.update(cx, |s, cx| {
        s.active_project = Some(project);
        s.right_pane_open = true;
        s.right_pane_lens = RightPaneLens::NewTab;
        cx.notify();
    });
    let window = cx.add_window(|window, cx| {
        let dock = cx.new(|cx| TerminalDock::new(state.clone(), window, cx));
        let agent = cx.new(|cx| AgentView::new(state.clone(), dock, window, cx));
        gpui_component::Root::new(agent, window, cx)
    });
    let handle: gpui::AnyWindowHandle = window.into();
    let mut vcx = VisualTestContext::from_window(handle, cx);
    let mut seen_columns = std::collections::BTreeSet::new();
    for (pane_w, viewport_w) in [
        (None, 1800.0_f32),
        (Some(420.0), 1400.0),
        (Some(300.0), 1400.0),
    ] {
        state.update(&mut vcx, |s, cx| {
            s.agent_right_pane_width = pane_w;
            cx.notify();
        });
        vcx.simulate_window_resize(handle, gpui::size(gpui::px(viewport_w), gpui::px(900.0)));
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        let tiles: Vec<gpui::Bounds<gpui::Pixels>> = [
            "rp-nt-term",
            "rp-nt-files",
            "rp-nt-changes",
            "rp-nt-browser",
            "rp-nt-art",
        ]
        .iter()
        .map(|id| vcx.debug_bounds(id).unwrap_or_else(|| panic!("{id} tile")))
        .collect();
        let first = tiles[0];
        for tile in &tiles {
            assert!(
                (f32::from(tile.size.width) - f32::from(first.size.width)).abs() < 0.5
                    && tile.size.height == first.size.height,
                "O-1 ({pane_w:?}): every tile shares one size, got {tiles:?}"
            );
        }
        let columns = tiles
            .iter()
            .filter(|t| t.origin.y == first.origin.y)
            .count();
        assert!(
            [5, 3, 2].contains(&columns),
            "O-1: balanced columns, got {columns}"
        );
        seen_columns.insert(columns);
    }
    assert!(
        seen_columns.len() > 1,
        "O-1: narrowing must re-balance: {seen_columns:?}"
    );
}
