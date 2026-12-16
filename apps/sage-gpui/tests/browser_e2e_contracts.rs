//! Contract tests for Wave 35 browser parity (`BP-0`, `BP-1`, `L1`, `R4`):
//! 1. Single lifecycle owner (`BrowserTabLifecycle`): 2s freeze, audio-keeps-awake + mute->freeze,
//!    30m unload, LRU-8 & 1.5 GiB eviction, hover pre-thaw (frozen only, never unloaded).
//! 2. Per-project tab scope, SQLite persistence (`Unloaded` on restart, 0 MB Chromium), chat-link
//!    URL dedupe, persistent profile OS lock + ephemeral fallback, popup gesture/orphan cleanup,
//!    launch-flag isolation, and artifact sandbox off-origin fetch/navigation denial.
//! 3. Live GPUI L1 first-click address-bar select-all & reserved browser chord gating (`Ctrl+T/W/L`).

use std::path::Path;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, KeyDownEvent, Keystroke, Modifiers, VisualTestContext};
use sage_gpui::browser::{
    ArtifactSandboxConfig, AwakeReason, BrowserChord, BrowserLifecyclePolicy, BrowserPane,
    BrowserTabLifecycle, BrowserTabState, LifecycleAction, MAX_NTP_RECENT_ORIGINS,
    MAX_OMNIBOX_SUGGESTIONS, MAX_URL_BYTES, OmniboxDecision, UrlSecurityKind,
    build_chromium_launch_args_for_mode, cached_local_dev_servers, classify_window_open_event,
    format_display_url, is_sandbox_request_allowed, load_recent_origins, looks_like_url,
    prepare_browser_profile, query_history_suggestions, reserved_browser_chord,
    resolve_omnibox_input, sandbox_fetch_command, sanitize_url_for_persistence, search_url,
    shared_host_is_alive, shared_host_memory_bytes, should_close_popup_target, url_security_kind,
};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::state::{RightPaneLens, WorkbenchState};
use sage_workbench_store::{BrowserPreferences, SearchEngine};
use serde_json::json;

#[test]
fn bp0_lifecycle_profile_lock_popup_and_sandbox_contracts() {
    // 1. Single lifecycle owner: freeze, audio exception, mute->freeze, 30m unload, LRU-8, mem cap,
    //    hover pre-thaw (frozen only, never unloaded).
    let policy = BrowserLifecyclePolicy::default();
    let mut lc = BrowserTabLifecycle::new(policy);
    let t0 = Instant::now();
    for id in 1..=11 {
        lc.register(id, BrowserTabState::Unloaded);
        assert_eq!(lc.on_hover_rest(id), None, "hover must never wake Unloaded");
    }
    let wake1 = lc.set_visible_tab(Some(1), t0);
    assert_eq!(
        wake1,
        vec![LifecycleAction::Wake {
            id: 1,
            from_frozen: false
        }]
    );
    lc.mark_awake(1, t0);
    // Audio-playing hidden tab stays Awake, then freezes 2s after mute.
    lc.set_audio_state(1, true, false, t0);
    lc.set_visible_tab(Some(2), t0);
    lc.mark_awake(2, t0);
    assert_eq!(lc.awake_reasons(1), vec![AwakeReason::PlayingAudio]);
    assert!(lc.tick(t0 + Duration::from_secs(5), 0).is_empty());
    assert_eq!(lc.state(1), BrowserTabState::Awake);
    let t_mute = t0 + Duration::from_secs(6);
    lc.set_audio_state(1, true, true, t_mute);
    assert_eq!(
        lc.tick(t_mute + Duration::from_secs(2), 0),
        vec![LifecycleAction::Freeze(1)]
    );
    assert_eq!(lc.on_hover_rest(1), Some(LifecycleAction::PreThaw(1)));
    assert_eq!(
        lc.on_hover_leave(1),
        Some(LifecycleAction::Freeze(1)),
        "W7: hover-out without selecting must re-freeze pre-thawed tab"
    );
    assert_eq!(lc.on_hover_leave(1), None);
    // W7: mark_unloaded moves a crashed/stopped tab back to Unloaded without immediately
    // auto-relaunching while still visible (preventing crash loops); switching away and back wakes it.
    lc.mark_unloaded(2);
    assert_eq!(lc.state(2), BrowserTabState::Unloaded);
    assert!(
        lc.set_visible_tab(Some(2), t_mute + Duration::from_secs(2))
            .is_empty(),
        "already-visible unloaded tab must not auto-relaunch in a crash loop"
    );
    let _ = lc.set_visible_tab(None, t_mute + Duration::from_secs(2));
    assert_eq!(
        lc.set_visible_tab(Some(2), t_mute + Duration::from_secs(2)),
        vec![LifecycleAction::Wake {
            id: 2,
            from_frozen: false
        }]
    );
    lc.mark_awake(2, t_mute + Duration::from_secs(2));
    // Fill > 8 frozen tabs -> LRU eviction unloads oldest frozen tab; mem cap evicts another.
    let mut now = t_mute + Duration::from_secs(3);
    for id in 3..=11 {
        lc.set_visible_tab(Some(id), now);
        lc.mark_awake(id, now);
        now += Duration::from_secs(3);
        let _ = lc.tick(now, 0);
    }
    assert!(lc.frozen_count() <= policy.max_frozen_tabs);
    let evicted = lc.tick(now, policy.max_memory_bytes + 1);
    assert_eq!(
        evicted
            .iter()
            .filter(|a| matches!(a, LifecycleAction::Unload(_)))
            .count(),
        1,
        "Y6: one over-cap RSS sample must evict exactly one frozen tab"
    );
    assert!(
        lc.tick(now, 0).is_empty(),
        "Y6: render-time tick(now, 0) must not cascade evictions from a stale RSS reading"
    );
    assert!(lc.transition_count() >= 10);

    // 2. Persistent profile lock + W1 hardened Default/Preferences + stale DevToolsActivePort cleanup.
    let prof_dir = std::env::temp_dir().join(format!("sage-bprof-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&prof_dir).unwrap();
    std::fs::write(
        prof_dir.join("DevToolsActivePort"),
        "9222\n/devtools/browser/x",
    )
    .unwrap();
    let (p1, warn1) = prepare_browser_profile(&prof_dir).expect("first profile lock");
    assert!(!p1.ephemeral && !warn1 && p1.dir == prof_dir);
    assert!(
        !prof_dir.join("DevToolsActivePort").exists(),
        "W1: stale DevToolsActivePort must be removed"
    );
    let prefs: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(prof_dir.join("Default").join("Preferences")).unwrap(),
    )
    .unwrap();
    assert_eq!(prefs["credentials_enable_service"], json!(false));
    assert_eq!(prefs["profile"]["password_manager_enabled"], json!(false));
    assert_eq!(prefs["autofill"]["profile_enabled"], json!(false));
    let (p2, warn2) = prepare_browser_profile(&prof_dir).expect("second profile fallback");
    assert!(p2.ephemeral && warn2 && p2.dir != prof_dir);
    let eph_dir = p2.dir.clone();
    drop(p2);
    assert!(
        !eph_dir.exists(),
        "ephemeral fallback must clean up on drop"
    );
    drop(p1);
    let (p3, warn3) = prepare_browser_profile(&prof_dir).expect("re-lock after release");
    assert!(!p3.ephemeral && !warn3);
    drop(p3);
    let _ = std::fs::remove_dir_all(&prof_dir);

    // 3. W1/W9: pipe-only args (no TCP debug port), password manager disabled, URL sanitization.
    let std_args = build_chromium_launch_args_for_mode(Path::new("p"), 1024, 720, None);
    assert!(std_args.iter().any(|a| a == "--remote-debugging-pipe"));
    assert!(
        !std_args
            .iter()
            .any(|a| a.contains("--remote-debugging-port"))
    );
    assert!(!std_args.iter().any(|a| a == "--mute-audio"));
    assert!(std_args.iter().any(|a| a == "--renderer-process-limit=12"));
    let sb_args = build_chromium_launch_args_for_mode(
        Path::new("p"),
        1024,
        720,
        Some("http://127.0.0.1:4321/preview"),
    );
    assert!(sb_args.iter().any(|a| a == "--remote-debugging-pipe"));
    assert!(sb_args.iter().any(|a| a == "--mute-audio"));
    assert!(sb_args.iter().any(|a| a == "--renderer-process-limit=2"));
    let cleaned = sanitize_url_for_persistence(
        "https://app.example/cb?code=secret123&tab=1#access_token=tok999",
        MAX_URL_BYTES,
    );
    assert!(
        !cleaned.contains("secret123") && !cleaned.contains("tok999") && !cleaned.contains('#')
    );
    assert!(cleaned.contains("tab=1"));

    // 4. Popup gesture gate + orphan target cleanup + artifact sandbox off-origin denial.
    assert_eq!(
        classify_window_open_event(&json!({
            "method": "Page.windowOpen",
            "params": { "url": "https://ok.example/a", "userGesture": false }
        })),
        None
    );
    assert_eq!(
        classify_window_open_event(&json!({
            "method": "Page.windowOpen",
            "params": { "url": "https://ok.example/a", "userGesture": true }
        }))
        .as_deref(),
        Some("https://ok.example/a")
    );
    let known_targets: std::collections::HashSet<String> =
        ["MAIN".to_owned()].into_iter().collect();
    assert_eq!(
        should_close_popup_target(
            &json!({
                "method": "Target.targetCreated",
                "params": { "targetInfo": { "type": "page", "targetId": "POP1", "openerId": "MAIN" } }
            }),
            &known_targets,
            false,
        )
        .as_deref(),
        Some("POP1")
    );
    assert_eq!(
        should_close_popup_target(
            &json!({
                "method": "Target.targetInfoChanged",
                "params": { "targetInfo": { "type": "page", "targetId": "NOOP1", "url": "https://popup.example/" } }
            }),
            &known_targets,
            false,
        )
        .as_deref(),
        Some("NOOP1"),
        "P3-11: Target.targetInfoChanged must close noopener popups that navigated after about:blank"
    );
    let sb_cfg = ArtifactSandboxConfig {
        allowed_url: "http://127.0.0.1:4321/preview".into(),
        auth_token: "tok".into(),
    };
    assert!(!is_sandbox_request_allowed(
        &sb_cfg,
        "https://evil.example/",
        "GET"
    ));
    assert_eq!(
        sandbox_fetch_command(
            &sb_cfg,
            &json!({
                "method": "Fetch.requestPaused",
                "params": { "requestId": "r1", "request": { "url": "http://127.0.0.1:9999/exfil", "method": "GET" } }
            })
        )
        .map(|(m, _)| m),
        Some("Fetch.failRequest")
    );

    // 5. Reserved browser shortcuts never fall through to remote page.
    let kd = |spec: &'static str| KeyDownEvent {
        keystroke: Keystroke::parse(spec).expect(spec),
        is_held: false,
        prefer_character_input: false,
    };
    let (kt, kw, kl) = if cfg!(target_os = "macos") {
        ("cmd-t", "cmd-w", "cmd-l")
    } else {
        ("ctrl-t", "ctrl-w", "ctrl-l")
    };
    assert_eq!(reserved_browser_chord(&kd(kt)), Some(BrowserChord::NewTab));
    assert_eq!(
        reserved_browser_chord(&kd(kw)),
        Some(BrowserChord::CloseTab)
    );
    assert_eq!(
        reserved_browser_chord(&kd(kl)),
        Some(BrowserChord::FocusAddressBar)
    );
    assert_eq!(
        reserved_browser_chord(&kd("f6")),
        Some(BrowserChord::FocusAddressBar)
    );
    assert_eq!(reserved_browser_chord(&kd("a")), None);

    // 6. BP-2 omnibox decision order, Show Full URL formatting, security icon, and search engines.
    assert!(
        looks_like_url("localhost:5173")
            && looks_like_url("docs.rs/gpui")
            && !looks_like_url("rust gpui")
    );
    assert_eq!(
        resolve_omnibox_input("rust", Some("https://docs.rs/gpui"), SearchEngine::Google),
        OmniboxDecision::Navigate("https://docs.rs/gpui".into())
    );
    for (raw, eng, want_prefix) in [
        (
            "localhost:5173",
            SearchEngine::Google,
            "http://localhost:5173/",
        ),
        ("example.com", SearchEngine::Google, "https://example.com/"),
        (
            "rust gpui",
            SearchEngine::Google,
            "https://www.google.com/search?q=rust+gpui",
        ),
        (
            "rust gpui",
            SearchEngine::DuckDuckGo,
            "https://duckduckgo.com/?q=rust+gpui",
        ),
        (
            "rust gpui",
            SearchEngine::Bing,
            "https://www.bing.com/search?q=rust+gpui",
        ),
    ] {
        assert_eq!(
            resolve_omnibox_input(raw, None, eng),
            OmniboxDecision::Navigate(want_prefix.into()),
            "{raw:?}"
        );
    }
    for bad in [
        "file:///C:/a.html",
        r"\\srv\share\a",
        "javascript:alert(1)",
        r"C:\Windows\win.ini",
    ] {
        assert!(
            matches!(
                resolve_omnibox_input(bad, None, SearchEngine::Google),
                OmniboxDecision::Refused(_)
            ),
            "{bad:?}"
        );
    }
    assert_eq!(
        format_display_url("https://example.com/docs?q=1", false),
        "example.com/docs?q=1"
    );
    assert_eq!(
        format_display_url("https://example.com/", false),
        "example.com"
    );
    assert_eq!(
        format_display_url("https://example.com/", true),
        "https://example.com/"
    );
    assert_eq!(
        url_security_kind(Some("https://a.example/")),
        UrlSecurityKind::SecureHttps
    );
    assert_eq!(
        url_security_kind(Some("http://localhost:3000/")),
        UrlSecurityKind::Loopback
    );
    assert_eq!(
        url_security_kind(Some("http://a.example/")),
        UrlSecurityKind::InsecureHttp
    );
    assert_eq!(
        search_url(SearchEngine::DuckDuckGo, "a b"),
        "https://duckduckgo.com/?q=a+b"
    );
}

#[gpui::test]
fn bp1_project_scope_persistence_url_dedupe_and_l1_address_select_all(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    let base = std::env::temp_dir().join(format!("sage-bp1-{}", uuid::Uuid::new_v4()));
    let profile = base.join("profile");
    let repo_a = base.join("repo-a");
    let repo_b = base.join("repo-b");
    for d in [&profile, &repo_a, &repo_b] {
        std::fs::create_dir_all(d).unwrap();
    }
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    assert_eq!(
        runtime.browser_profile_dir(),
        profile.join("browser-profile")
    );
    let proj_a = runtime.create_project(&repo_a).unwrap().project.unwrap();
    let proj_b = runtime.create_project(&repo_b).unwrap().project.unwrap();

    // 1. Per-project tab isolation + chat-link URL dedupe (including scheme-less P3-13) + L6 active restore.
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    let (tab_a1, tab_a_dup) = state.update(cx, |s, cx| {
        s.active_project = Some(proj_a.clone());
        let t1 = s
            .open_or_focus_browser_url("https://example.com".into(), cx)
            .unwrap();
        let t_dup = s
            .open_or_focus_browser_url("example.com".into(), cx)
            .unwrap();
        (t1, t_dup)
    });
    assert_eq!(
        tab_a1, tab_a_dup,
        "P3-13: chat link (with or without scheme) must focus existing normalized URL"
    );
    let tab_b1 = state.update(cx, |s, cx| {
        s.active_project = Some(proj_b.clone());
        s.sync_right_pane_browser_tabs_for_active_project();
        assert!(s.active_project_browser_tabs().is_empty());
        assert!(!s.right_pane_tabs.contains(&RightPaneLens::Browser(tab_a1)));
        s.open_new_browser_tab(Some("https://b.example/".into()), cx)
            .unwrap()
    });
    state.update(cx, |s, _| {
        s.active_project = Some(proj_a.clone());
        s.sync_right_pane_browser_tabs_for_active_project();
        assert!(s.right_pane_tabs.contains(&RightPaneLens::Browser(tab_a1)));
        assert!(!s.right_pane_tabs.contains(&RightPaneLens::Browser(tab_b1)));
        s.flush_browser_tab_persistence();
    });
    cx.run_until_parked();

    // Y4 + Y8: opening tab A2 makes A2 the sole active tab; opening & closing A3 leaves A3 gone
    // across restart after synchronous flush through the single serial writer.
    let (tab_a2, tab_a3) = state.update(cx, |s, cx| {
        s.active_project = Some(proj_a.clone());
        let a2 = s
            .open_new_browser_tab(Some("https://second.example/".into()), cx)
            .unwrap();
        let a3 = s
            .open_new_browser_tab(Some("https://temp.example/".into()), cx)
            .unwrap();
        s.close_right_pane_tab(RightPaneLens::Browser(a3), cx);
        s.open_right_pane_lens(RightPaneLens::Browser(a2), cx);
        s.flush_browser_tab_persistence();
        (a2, a3)
    });
    cx.run_until_parked();

    // Y12 (R4): dev-server cache reuses recent probe without opening a second TCP connection.
    {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        let ln = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let p = ln.local_addr().unwrap().port();
        let _ = ln.set_nonblocking(true);
        let hits = Arc::new(AtomicUsize::new(0));
        let done = Arc::new(AtomicBool::new(false));
        let (h, d) = (Arc::clone(&hits), Arc::clone(&done));
        let t = std::thread::spawn(move || {
            while !d.load(Ordering::Relaxed) {
                match ln.accept() {
                    Ok(_) => {
                        h.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        assert_eq!(cached_local_dev_servers(&[p], true), vec![p]);
        let wait_until = Instant::now() + Duration::from_millis(200);
        while hits.load(Ordering::Relaxed) == 0 && Instant::now() < wait_until {
            std::thread::sleep(Duration::from_millis(5));
        }
        let after_first = hits.load(Ordering::Relaxed);
        assert!(after_first >= 1);
        assert_eq!(cached_local_dev_servers(&[p], false), vec![p]);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(
            hits.load(Ordering::Relaxed),
            after_first,
            "R4/Y12: cached dev-server probe must not re-connect within TTL"
        );
        done.store(true, Ordering::Relaxed);
        let _ = t.join();
    }

    // Simulate app restart: restored tabs load Unloaded (0 MB Chromium), L6+Y4 restores A2!
    let saved_prefs = runtime
        .settings()
        .set_browser_preferences(BrowserPreferences {
            show_full_url: false,
            search_engine: SearchEngine::DuckDuckGo,
        })
        .expect("save browser prefs");
    assert_eq!(
        runtime.settings().browser_preferences().unwrap(),
        saved_prefs
    );
    let hist = runtime.browsing_history();
    for i in 1..=10usize {
        hist.record_visit(
            "browser-1",
            &format!("https://site{i}.example/page"),
            Some(&format!("Site {i}")),
        );
    }
    assert!(query_history_suggestions(&hist, "site").len() <= MAX_OMNIBOX_SUGGESTIONS);
    assert_eq!(load_recent_origins(&hist).len(), MAX_NTP_RECENT_ORIGINS);

    let restarted = cx.new(|_| WorkbenchState::new(runtime.clone()));
    restarted.update(cx, |s, _| {
        s.active_project = Some(proj_a.clone());
        s.right_pane_lens = RightPaneLens::NewTab;
        s.sync_right_pane_browser_tabs_for_active_project();
        assert_eq!(
            s.browser_tabs.len(),
            3,
            "Y8: closed tab A3 must not resurrect on restart"
        );
        assert!(!s.browser_tabs.iter().any(|t| t.id == tab_a3));
        assert!(
            s.browser_tabs
                .iter()
                .all(|t| t.lifecycle_state == BrowserTabState::Unloaded)
        );
        assert_eq!(
            s.right_pane_lens,
            RightPaneLens::Browser(tab_a2),
            "Y4/L6: restart must restore last-active tab A2 (not older tab A1)"
        );
    });
    assert!(!shared_host_is_alive(), "startup must keep 0 MB Chromium");
    assert_eq!(shared_host_memory_bytes(), 0);

    // 2. BP-3 NTP renders centred search + Running on this machine with 0 MB Chromium, then
    //    BP-2 Loading shows Stop + progress bar + Escape stops loading, then L1 select-all works.
    let ntp_tab = state.update(cx, |s, cx| {
        s.active_project = Some(proj_a.clone());
        s.open_new_browser_tab(None, cx).unwrap()
    });
    let (pane_ent, vcx_window) = {
        let mut holder = None;
        let win = cx.add_window(|window, cx| {
            let p = cx.new(|cx| BrowserPane::new_for_tab(state.clone(), ntp_tab, window, cx));
            holder = Some(p.clone());
            gpui_component::Root::new(p, window, cx)
        });
        (holder.unwrap(), win)
    };
    let mut vcx = VisualTestContext::from_window(vcx_window.into(), cx);
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("browser-ntp-search").is_some(),
        "BP-3: NTP search box"
    );
    assert!(
        vcx.debug_bounds("browser-ntp-dev-section").is_some(),
        "BP-3: dev servers section"
    );
    assert!(
        !shared_host_is_alive(),
        "BP-3: blank NTP must keep 0 MB Chromium"
    );

    pane_ent.update_in(&mut vcx, |bp, window, cx| {
        bp.load_url("https://example.com/".into(), window, cx);
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("browser-stop").is_some(),
        "BP-2: Reload turns into Stop while loading"
    );
    assert!(
        vcx.debug_bounds("browser-loading-bar").is_some(),
        "BP-2: progress bar while loading"
    );
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("browser-loading-bar").is_none(),
        "BP-2: Escape stops loading"
    );

    // L1-again: with default show_full_url=false (shortened "example.com" expands to full URL on
    // focus), real mouse-down + 1px-jitter mouse-up must select the whole URL so typing "q"
    // replaces it instead of appending "https://example.com/q"!
    state.update(&mut vcx, |s, cx| {
        s.browser_prefs.show_full_url = false;
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let bar_center = vcx
        .debug_bounds("browser-url-bar")
        .expect("browser-url-bar bounds")
        .center();
    vcx.simulate_mouse_down(bar_center, gpui::MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(
        gpui::point(bar_center.x + gpui::px(1.5), bar_center.y),
        Some(gpui::MouseButton::Left),
        Modifiers::none(),
    );
    vcx.simulate_mouse_up(
        gpui::point(bar_center.x + gpui::px(1.5), bar_center.y),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.simulate_input("q");
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let final_url = pane_ent.read_with(&vcx, |bp, _| bp.current_url().map(str::to_owned));
    assert_eq!(
        final_url.as_deref(),
        Some("https://www.google.com/search?q=q"),
        "L1-again: real click with show_full_url=false + typing 'q' must replace URL, never append"
    );

    // W10 (P2-8): focusing the BrowserPane preview surface and sending Ctrl+T / Cmd+T opens a new
    // Browser tab through the real action binding (never swallowed by page).
    vcx.update(|_, cx| sage_gpui::shell::register_keybindings(cx));
    let tabs_before = state.read_with(&vcx, |s, _| s.browser_tabs.len());
    let chord = if cfg!(target_os = "macos") {
        "cmd-t"
    } else {
        "ctrl-t"
    };
    vcx.simulate_keystrokes(chord);
    vcx.run_until_parked();
    let tabs_after = state.read_with(&vcx, |s, _| s.browser_tabs.len());
    assert_eq!(
        tabs_after,
        tabs_before + 1,
        "W10: Ctrl+T on focused BrowserPane must open a new browser tab"
    );
    // P3-17: real Ctrl+F / Cmd+F keystroke on BrowserPane opens the find-in-page bar.
    let find_chord = if cfg!(target_os = "macos") {
        "cmd-f"
    } else {
        "ctrl-f"
    };
    vcx.simulate_keystrokes(find_chord);
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("browser-find-bar").is_some(),
        "P3-17: Ctrl+F on BrowserPane must open the rendered find bar"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[gpui::test]
fn w1_w6_w10_real_chromium_pipe_no_debug_port_and_sandbox_denial(cx: &mut gpui::TestAppContext) {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    cx.update(gpui_component::init);
    cx.background_executor.allow_parking();
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local test server");
    let port = listener.local_addr().unwrap().port();
    let _ = listener.set_nonblocking(true);
    // Y12: separate off-origin listener on a distinct port so /exfil tests true cross-origin denial.
    let exfil_listener = TcpListener::bind("127.0.0.1:0").expect("bind off-origin exfil listener");
    let exfil_port = exfil_listener.local_addr().unwrap().port();
    let _ = exfil_listener.set_nonblocking(true);
    let stop = Arc::new(AtomicBool::new(false));
    let exfil_hits = Arc::new(AtomicUsize::new(0));
    let page_hits = Arc::new(AtomicUsize::new(0));
    let sb_hits = Arc::new(AtomicUsize::new(0));
    let (stop_t, exfil_t, page_t, sb_t) = (
        Arc::clone(&stop),
        Arc::clone(&exfil_hits),
        Arc::clone(&page_hits),
        Arc::clone(&sb_hits),
    );
    let server = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while !stop_t.load(Ordering::Relaxed) {
            if let Ok((mut s, _)) = exfil_listener.accept() {
                exfil_t.fetch_add(1, Ordering::Relaxed);
                let _ = s.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nexfil",
                );
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let (extra_hdr, body) = if path.starts_with("/exfil") {
                        exfil_t.fetch_add(1, Ordering::Relaxed);
                        ("", "exfil".to_owned())
                    } else if path.starts_with("/login") {
                        (
                            "Set-Cookie: sid=bp7ok; Path=/; Max-Age=3600; HttpOnly\r\n",
                            "<!doctype html><title>LoggedIn</title>ok".to_owned(),
                        )
                    } else if path.starts_with("/whoami") {
                        let signed_in = req.lines().any(|l| {
                            l.to_ascii_lowercase().starts_with("cookie:") && l.contains("sid=bp7ok")
                        });
                        let title = if signed_in { "signed-in" } else { "signed-out" };
                        ("", format!("<!doctype html><title>{title}</title>{title}"))
                    } else if path.starts_with("/sandbox") {
                        sb_t.fetch_add(1, Ordering::Relaxed);
                        (
                            "",
                            format!(
                                "<!doctype html><title>SB</title><input id='q' autofocus oninput=\"document.title='sb:'+this.value\" style='position:fixed;inset:0;width:100vw;height:100vh'><script>try{{fetch('http://127.0.0.1:{exfil_port}/exfil')}}catch(_){{}}try{{location.href='http://127.0.0.1:{exfil_port}/exfil'}}catch(_){{}}try{{window.open('http://127.0.0.1:{exfil_port}/exfil','_blank','noopener')}}catch(_){{}}</script>ok"
                            ),
                        )
                    } else {
                        page_t.fetch_add(1, Ordering::Relaxed);
                        (
                            "",
                            "<!doctype html><title>PipePage</title><input id='q' autofocus oninput=\"document.title='pg:'+this.value\" style='position:fixed;inset:0;width:100vw;height:100vh'><script>if(Object.getOwnPropertySymbols(window).length>0)document.title='SYM_LEAK';</script>".to_owned(),
                        )
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n{extra_hdr}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    let base = std::env::temp_dir().join(format!("sage-w1-pipe-{}", uuid::Uuid::new_v4()));
    let profile = base.join("profile");
    std::fs::create_dir_all(&profile).unwrap();
    let runtime = BackendRuntime::open_in(profile).expect("open runtime");
    let bprof = runtime.browser_profile_dir();
    let state = cx.new(|_| WorkbenchState::new(runtime));
    let tab_id = state.update(cx, |s, cx| s.open_new_browser_tab(None, cx).unwrap());

    let (pane_ent, win) = {
        let mut holder = None;
        let w = cx.add_window(|window, cx| {
            let p = cx.new(|cx| BrowserPane::new_for_tab(state.clone(), tab_id, window, cx));
            holder = Some(p.clone());
            gpui_component::Root::new(p, window, cx)
        });
        (holder.unwrap(), w)
    };
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    let page_url = format!("http://127.0.0.1:{port}/page");
    pane_ent.update_in(&mut vcx, |bp, window, cx| {
        bp.load_url(page_url, window, cx);
    });
    let deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < deadline {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        if pane_ent.read_with(&vcx, |bp, _| bp.tab_title() == Some("PipePage")) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let err_info = format!(
        "page_hits={} url={:?} toasts={:?}",
        page_hits.load(Ordering::Relaxed),
        pane_ent.read_with(&vcx, |bp, _| bp.current_url().map(str::to_owned)),
        state.read_with(&vcx, |s, _| s
            .toasts
            .iter()
            .map(|t| t.message.clone())
            .collect::<Vec<_>>()),
    );
    let loaded_title = pane_ent.read_with(&vcx, |bp, _| bp.tab_title().map(str::to_owned));
    assert_ne!(
        loaded_title.as_deref(),
        Some("SYM_LEAK"),
        "BB25/Y3: page must not observe leaked Symbol properties on window"
    );
    assert_eq!(
        loaded_title,
        Some("PipePage".to_owned()),
        "W1: real Chromium over --remote-debugging-pipe must load /page ({err_info})"
    );
    assert!(
        !bprof.join("DevToolsActivePort").exists(),
        "W1: --remote-debugging-pipe must NEVER create DevToolsActivePort"
    );
    assert!(
        shared_host_memory_bytes() > 0,
        "W6: shared_host_memory_bytes must report real Chromium RSS > 0"
    );
    // Z1 + R4: clicking browser-live-frame and typing via BOTH simulate_keystrokes AND
    // simulate_input (Windows WM_CHAR / EntityInputHandler path, including `[` `]`) reaches the page!
    vcx.update(|_, cx| sage_gpui::shell::register_keybindings(cx));
    let sidebar_before = state.read_with(&vcx, |s, _| s.sidebar_collapsed);
    let frame_b = vcx
        .debug_bounds("browser-live-frame")
        .expect("Z1: browser-live-frame bounds");
    vcx.simulate_click(frame_b.center(), Modifiers::none());
    vcx.simulate_keystrokes("h i [ ]");
    let type_deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < type_deadline {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        if pane_ent.read_with(&vcx, |bp, _| bp.tab_title() == Some("pg:hi[]")) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        state.read_with(&vcx, |s, _| s.sidebar_collapsed),
        sidebar_before,
        "BB25/R4: typing `[` / `]` via real keybindings on focused BrowserPage must not toggle sidebar"
    );
    assert_eq!(
        pane_ent.read_with(&vcx, |bp, _| bp.tab_title().map(str::to_owned)),
        Some("pg:hi[]".to_owned()),
        "Z1/R4: keystrokes (incl. []) must reach the page input through real keybindings"
    );

    // BP-7 real Chromium: /login sets HttpOnly cookie -> /whoami is "signed-in" ->
    // clear_site_data_for_origin clears it -> /whoami is "signed-out".
    let wait_title = |vcx: &mut VisualTestContext, want: &str| {
        let dl = Instant::now() + Duration::from_secs(6);
        while Instant::now() < dl {
            vcx.run_until_parked();
            vcx.update(|w, cx| w.draw(cx).clear(cx));
            if pane_ent.read_with(vcx, |bp, _| bp.tab_title() == Some(want)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let origin = format!("http://127.0.0.1:{port}");
    pane_ent.update_in(&mut vcx, |bp, w, cx| {
        bp.load_url(format!("{origin}/login"), w, cx)
    });
    wait_title(&mut vcx, "LoggedIn");
    pane_ent.update_in(&mut vcx, |bp, w, cx| {
        bp.load_url(format!("{origin}/whoami"), w, cx)
    });
    wait_title(&mut vcx, "signed-in");
    assert_eq!(
        pane_ent.read_with(&vcx, |bp, _| bp.tab_title().map(str::to_owned)),
        Some("signed-in".to_owned())
    );
    assert_eq!(
        sage_gpui::browser::clear_site_data_for_origin(&origin),
        Ok(true)
    );
    pane_ent.update_in(&mut vcx, |bp, w, cx| {
        bp.load_url(format!("{origin}/whoami"), w, cx)
    });
    wait_title(&mut vcx, "signed-out");
    assert_eq!(
        pane_ent.read_with(&vcx, |bp, _| bp.tab_title().map(str::to_owned)),
        Some("signed-out".to_owned()),
        "BP-7: clear_site_data_for_origin must clear HttpOnly cookies in real Chromium"
    );

    // W10: real Chromium artifact sandbox loads /sandbox and blocks off-origin fetch + navigation.
    let sb_url = format!("http://127.0.0.1:{port}/sandbox");
    let sb_url_arg = sb_url.clone();
    let (sb_ent, sb_win) = {
        let mut holder = None;
        let w = cx.add_window(|window, cx| {
            let p = cx.new(|cx| {
                BrowserPane::new_artifact_sandbox(
                    state.clone(),
                    sb_url_arg.clone(),
                    "tok-w10".into(),
                    window,
                    cx,
                )
            });
            holder = Some(p.clone());
            gpui_component::Root::new(p, window, cx)
        });
        (holder.unwrap(), w)
    };
    let mut sb_vcx = VisualTestContext::from_window(sb_win.into(), cx);
    sb_ent.update_in(&mut sb_vcx, |bp, window, cx| {
        bp.load_url(sb_url, window, cx);
    });
    let sb_deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < sb_deadline {
        sb_vcx.run_until_parked();
        sb_vcx.update(|w, cx| w.draw(cx).clear(cx));
        if sb_hits.load(Ordering::Relaxed) > 0 {
            std::thread::sleep(Duration::from_millis(600));
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        sb_hits.load(Ordering::Relaxed) >= 1,
        "W10: real Chromium sandbox must load allowed /sandbox document"
    );
    assert_eq!(
        exfil_hits.load(Ordering::Relaxed),
        0,
        "W10: real Chromium sandbox must block both fetch and navigation to /exfil"
    );
    // X1: HTML artifact sandbox also tracks preview_focus on browser-live-frame and forwards keys.
    let sb_b = sb_vcx
        .debug_bounds("browser-live-frame")
        .expect("X1: sandbox browser-live-frame bounds");
    sb_vcx.simulate_click(sb_b.center(), Modifiers::none());
    sb_vcx.simulate_keystrokes("o k");
    let sb_type_deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < sb_type_deadline {
        sb_vcx.run_until_parked();
        sb_vcx.update(|w, cx| w.draw(cx).clear(cx));
        if sb_ent.read_with(&sb_vcx, |bp, _| bp.tab_title() == Some("sb:ok")) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        sb_ent.read_with(&sb_vcx, |bp, _| bp.tab_title().map(str::to_owned)),
        Some("sb:ok".to_owned()),
        "X1: keystrokes on focused sandbox browser-live-frame must reach artifact input"
    );

    stop.store(true, Ordering::Relaxed);
    let _ = server.join();
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn wave38_omnibox_refusal_history_commit_and_origin_sanitization() {
    use sage_gpui::browser::{
        OmniboxDecision, load_recent_origins, resolve_omnibox_input, sanitize_history_url,
    };
    use sage_workbench_store::SearchEngine;

    // X6: local paths (POSIX, home, backslash, drive-relative, env var) and userinfo@ are refused inline.
    for blocked in [
        "/etc/passwd",
        "~/.ssh/config",
        r"a\b\c",
        "C:file.txt",
        r"%APPDATA%\Sage",
        "user:pass@example.com",
        "https://user:pass@example.com/secret",
    ] {
        assert!(
            matches!(
                resolve_omnibox_input(blocked, None, SearchEngine::Google),
                OmniboxDecision::Refused(_)
            ),
            "X6: omnibox must refuse {blocked:?} instead of searching"
        );
    }

    // X2 & P3-8 & P3-9: TabNavigation commits once across repeated frames, strips secret params
    // and fragments before persisting, and NTP Recent tiles target the clean origin.
    let clean = sanitize_history_url(
        "https://app.example.com/cb?page=2&code=oauth123&access_token=tok999#access_token=frag",
    )
    .expect("sanitized url");
    assert_eq!(clean, "https://app.example.com/cb?page=2");

    let tmp_hist = std::env::temp_dir().join(format!("sage-hist-{}", uuid::Uuid::new_v4()));
    let _ = std::fs::create_dir_all(&tmp_hist);
    let hist = sage_browser::BrowsingHistory::open(tmp_hist.join("hist.db"));
    let mut nav = sage_browser::TabNavigation::new(false);
    nav.start(1, &clean);
    nav.finish("browser-1", 1, Some(&clean), &hist);
    for _ in 0..5 {
        nav.set_document_title("browser-1", &clean, "App Title", &hist);
    }
    let page = hist.page(String::new(), None, 20).expect("history page");
    assert_eq!(
        page.visits.len(),
        1,
        "X2: repeated frames/title ticks on one URL must write exactly 1 visit row"
    );
    assert_eq!(page.visits[0].url, clean);
    let recent = load_recent_origins(&hist);
    assert_eq!(recent.len(), 1);
    assert_eq!(
        recent[0].origin_url, "https://app.example.com",
        "P3-8: NTP Recent tile must navigate to origin, not full path/query"
    );
    let _ = std::fs::remove_dir_all(&tmp_hist);
}

#[test]
fn wave40_browser_profile_cdp_id_and_ctrl_f_contracts() {
    use sage_gpui::browser::{
        BrowserChord, cleanup_legacy_sibling_browser_profile_checked, extract_top_level_cdp_id,
        reserved_browser_chord,
    };

    // BB18 + P3-11: top-level JSON `"id"` ignores nested `"params":{"id":99}` and survives a
    // multi-byte UTF-8 character straddling the 4096-byte prefix slice boundary.
    assert_eq!(
        extract_top_level_cdp_id(br#"{"params":{"id":99},"id":42,"result":{}"#),
        Some(42)
    );
    assert_eq!(extract_top_level_cdp_id(br#"{"params":{"id":99}"#), None);
    let mut wide_utf8 = format!(r#"{{"id":77,"result":{{"text":"{}"}}}}"#, "a".repeat(4069));
    wide_utf8.insert(4095, 'é');
    assert_eq!(
        extract_top_level_cdp_id(wide_utf8.as_bytes()),
        Some(77),
        "P3-11: multi-byte UTF-8 straddling byte 4096 must not drop top-level id"
    );

    // BB9: legacy sibling browser-profile cleanup refuses non-default dirs and unmarked dirs,
    // and removes marked unlocked default sibling dirs only.
    let tmp = std::env::temp_dir().join(format!("sage-bb9-{}", uuid::Uuid::new_v4()));
    let prof = tmp.join("profile");
    let legacy = tmp.join("browser-profile");
    std::fs::create_dir_all(&prof).unwrap();
    std::fs::create_dir_all(&legacy).unwrap();
    assert!(!cleanup_legacy_sibling_browser_profile_checked(&prof, None));
    assert!(
        legacy.exists(),
        "BB9: custom SAGE_PROFILE_DIR must never delete sibling"
    );
    assert!(!cleanup_legacy_sibling_browser_profile_checked(
        &prof,
        Some(&prof)
    ));
    assert!(
        legacy.exists(),
        "BB9: unmarked sibling browser-profile must not be deleted"
    );
    std::fs::write(legacy.join(".sage-browser-profile.lock"), b"").unwrap();
    assert!(cleanup_legacy_sibling_browser_profile_checked(
        &prof,
        Some(&prof)
    ));
    assert!(
        !legacy.exists(),
        "BB9: marked unlocked default sibling should be cleaned"
    );
    let _ = std::fs::remove_dir_all(&tmp);

    // BB23: Ctrl+F / Cmd+F is reserved as BrowserChord::FindInPage.
    let chord_ev = gpui::KeyDownEvent {
        keystroke: gpui::Keystroke {
            modifiers: if cfg!(target_os = "macos") {
                gpui::Modifiers::command()
            } else {
                gpui::Modifiers::control()
            },
            key: "f".into(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    };
    assert_eq!(
        reserved_browser_chord(&chord_ev),
        Some(BrowserChord::FindInPage)
    );
}

#[gpui::test]
fn bp7_clear_data_history_settings_and_site_info_contracts(cx: &mut gpui::TestAppContext) {
    use sage_gpui::browser::{
        ClearBrowsingDataRequest, ClearTimeRange, clear_browsing_data, origin_of_url,
    };
    use sage_gpui::settings::SettingsView;
    use sage_gpui::state::SettingsSection;

    cx.update(gpui_component::init);
    cx.background_executor.allow_parking();
    let base = std::env::temp_dir().join(format!("sage-bp7-{}", uuid::Uuid::new_v4()));
    let profile = base.join("profile");
    std::fs::create_dir_all(&profile).unwrap();
    let rt = BackendRuntime::open_in(profile).expect("open runtime");
    let bprof = rt.browser_profile_dir();
    let default_dir = bprof.join("Default");
    std::fs::create_dir_all(default_dir.join("Cache")).unwrap();
    std::fs::write(default_dir.join("Cookies"), b"cookie-bytes").unwrap();
    std::fs::write(default_dir.join("Cache").join("entry"), b"cache").unwrap();

    let hist = rt.browsing_history();
    hist.record_visit("browser-1", "https://alpha.example/home", Some("Alpha"));
    hist.record_visit("browser-1", "https://beta.example/docs", Some("Beta"));
    assert_eq!(
        origin_of_url("https://alpha.example:8443/home?x=1"),
        Some("https://alpha.example:8443".into())
    );
    assert_eq!(origin_of_url("file:///C:/a.html"), None);

    // 1. Time-ranged clear removes recent history but leaves offline cookies & cache intact.
    let ranged = clear_browsing_data(
        &ClearBrowsingDataRequest {
            range: ClearTimeRange::LastHour,
            clear_history: true,
            clear_cookies: true,
            clear_cache: true,
        },
        &hist,
        &bprof,
    )
    .expect("ranged clear");
    assert_eq!(ranged.history_removed, 2);
    assert!(!ranged.cookies_cleared && !ranged.cache_cleared);
    assert!(default_dir.join("Cookies").exists());
    assert!(default_dir.join("Cache").exists());

    // 2. All-time clear removes offline cookies & cache files and clears remaining history.
    hist.record_visit("browser-1", "https://gamma.example/", Some("Gamma"));
    let all = clear_browsing_data(
        &ClearBrowsingDataRequest {
            range: ClearTimeRange::AllTime,
            clear_history: true,
            clear_cookies: true,
            clear_cache: true,
        },
        &hist,
        &bprof,
    )
    .expect("all-time clear");
    assert_eq!(all.history_removed, 1);
    assert!(all.cookies_cleared && all.cache_cleared);
    assert!(!default_dir.join("Cookies").exists());
    assert!(!default_dir.join("Cache").exists());

    // 3. Real BrowserPane address-bar site-info popover opens on security icon click and closes on Escape.
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let tab_id = state.update(cx, |s, cx| s.open_new_browser_tab(None, cx).unwrap());
    let (bp_ent, bp_win) = {
        let mut holder = None;
        let w = cx.add_window(|window, cx| {
            let p = cx.new(|cx| BrowserPane::new_for_tab(state.clone(), tab_id, window, cx));
            holder = Some(p.clone());
            gpui_component::Root::new(p, window, cx)
        });
        (holder.unwrap(), w)
    };
    let mut bp_vcx = VisualTestContext::from_window(bp_win.into(), cx);
    bp_ent.update_in(&mut bp_vcx, |bp, window, cx| {
        bp.load_url("https://alpha.example/home".into(), window, cx);
    });
    bp_vcx.run_until_parked();
    bp_vcx.update(|w, cx| w.draw(cx).clear(cx));
    let sec_b = bp_vcx
        .debug_bounds("browser-url-security")
        .expect("security icon bounds");
    bp_vcx.simulate_click(sec_b.center(), Modifiers::none());
    bp_vcx.run_until_parked();
    bp_vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        bp_vcx.debug_bounds("browser-site-info").is_some()
            && bp_vcx.debug_bounds("browser-site-clear-data").is_some(),
        "BP-7: clicking security icon must open site-info popover with per-site Clear button"
    );
    bp_vcx.update(|_, cx| sage_gpui::shell::register_keybindings(cx));
    bp_vcx.simulate_keystrokes("escape");
    bp_vcx.run_until_parked();
    bp_vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        bp_vcx.debug_bounds("browser-site-info").is_none(),
        "BP-7: Escape must close the site-info popover"
    );

    // 4. Real SettingsView > Browser Clear browsing data modal disables cookies/cache for non-All-time ranges.
    hist.record_visit("browser-1", "https://docs.rs/gpui", Some("GPUI Docs"));
    state.update(cx, |s, cx| {
        s.open_settings_section(SettingsSection::Browser, cx);
    });
    let st_win = state.clone();
    let (_sv, sv_vcx) = cx.add_window_view(move |window, cx| {
        gpui_component::Root::new(
            cx.new(|cx| SettingsView::new(st_win, window, cx)),
            window,
            cx,
        )
    });
    let wh = sv_vcx.update(|w, _| w.window_handle());
    sv_vcx.simulate_window_resize(wh, gpui::size(gpui::px(1100.0), gpui::px(900.0)));
    for _ in 0..4 {
        sv_vcx.run_until_parked();
        sv_vcx.update(|w, cx| w.draw(cx).clear(cx));
    }
    let open_clear = sv_vcx
        .debug_bounds("browser-open-clear-data")
        .expect("BP-7 Clear browsing data button");
    sv_vcx.simulate_click(open_clear.center(), Modifiers::none());
    sv_vcx.run_until_parked();
    sv_vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        sv_vcx.debug_bounds("browser-clear-data-modal").is_some()
            && sv_vcx
                .debug_bounds("browser-clear-chk-cookies:enabled")
                .is_some(),
        "BP-7: All time range enables Cookies & site data checkbox"
    );
    let last_hr = sv_vcx
        .debug_bounds("browser-clear-range-last-hour")
        .expect("Last hour chip");
    sv_vcx.simulate_click(last_hr.center(), Modifiers::none());
    sv_vcx.run_until_parked();
    sv_vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        sv_vcx
            .debug_bounds("browser-clear-chk-cookies:disabled")
            .is_some()
            && sv_vcx
                .debug_bounds("browser-clear-chk-cache:disabled")
                .is_some(),
        "BP-7: non-All-time range must disable Cookies and Cache checkboxes"
    );
    let _ = std::fs::remove_dir_all(&base);
}
