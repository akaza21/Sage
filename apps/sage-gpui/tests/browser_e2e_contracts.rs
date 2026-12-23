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
    ArtifactSandboxConfig, AwakeReason, BrowserChord, BrowserLifecyclePolicy, BrowserNavError,
    BrowserPane, BrowserTabLifecycle, BrowserTabState, LifecycleAction, MAX_NTP_RECENT_ORIGINS,
    MAX_OMNIBOX_SUGGESTIONS, MAX_URL_BYTES, OmniboxDecision, PopupTargetAction, UrlSecurityKind,
    build_chromium_launch_args_for_mode, cache_favicon_png, cached_local_dev_servers,
    classify_popup_target, compute_physical_browser_viewport, decode_admitted_favicon_data_url,
    format_display_url, is_sandbox_request_allowed, load_recent_origins, looks_like_url,
    prepare_browser_profile, query_history_suggestions, reserved_browser_chord,
    resolve_omnibox_input, sandbox_fetch_command, sanitize_url_for_persistence, search_url,
    shared_host_is_alive, shared_host_is_alive_or_launching, shared_host_memory_bytes,
    url_security_kind,
};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::state::{RightPaneLens, WorkbenchState};
use sage_workbench_store::{BrowserPreferences, SearchEngine};
use serde_json::json;

/// Live-browser contracts here assert process-global state: the one shared Chromium host (its RSS,
/// profile files, cookie store and visible window), plus the downloads registry and staging dir.
/// Parallel test threads would mutate it under each other, which never happens inside one app.
/// Hold this guard for the whole test; it starts once the previous holder's shared host exited
/// (or finished a launch begun by a tab dropped mid-launch).
static BROWSER_GLOBALS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn serial_browser_globals() -> std::sync::MutexGuard<'static, ()> {
    let guard = BROWSER_GLOBALS_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let deadline = Instant::now() + Duration::from_secs(10);
    while shared_host_is_alive_or_launching() {
        assert!(
            Instant::now() < deadline,
            "previous browser test leaked a live shared Chromium host"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    guard
}

fn stop_inflight_navigation(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    if let Some(bounds) = vcx.debug_bounds("browser-stop") {
        vcx.simulate_click(bounds.center(), Modifiers::none());
        vcx.run_until_parked();
    }
}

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

    // 3. W1/W9 + W51-P3-5/6: pipe-only args (no TCP debug port), password manager disabled, URL sanitization.
    let std_args = build_chromium_launch_args_for_mode(Path::new("p"), 1024, 720, None);
    assert!(std_args.iter().any(|a| a == "--remote-debugging-pipe"));
    assert!(
        !std_args
            .iter()
            .any(|a| a.contains("--remote-debugging-port"))
    );
    assert!(!std_args.iter().any(|a| a == "--mute-audio"));
    assert!(std_args.iter().any(|a| a == "--renderer-process-limit=12"));
    assert!(
        !std_args
            .iter()
            .any(|a| a == "--force-device-scale-factor=3"),
        "W55-P2-2: never hardcode --force-device-scale-factor=3 on standard launches"
    );
    assert_eq!(std_args.last().map(String::as_str), Some("about:blank"));
    // W55-P2-3: PhysicalViewport is the single production source for 4096 physical cap & clip_scale.
    let capped =
        compute_physical_browser_viewport(true, (1024, 720), Some((2560.0, 1440.0)), 200, 2.0);
    assert_eq!(
        (capped.physical_width, capped.physical_height),
        (4096, 2304)
    );
    assert!((capped.clip_scale() - 0.8).abs() < 0.01);
    let sb_args = build_chromium_launch_args_for_mode(
        Path::new("p"),
        1024,
        720,
        Some("http://127.0.0.1:4321/preview"),
    );
    assert!(sb_args.iter().any(|a| a == "--remote-debugging-pipe"));
    assert!(sb_args.iter().any(|a| a == "--mute-audio"));
    assert!(sb_args.iter().any(|a| a == "--renderer-process-limit=2"));
    assert!(
        !sb_args
            .iter()
            .any(|a| a.starts_with("--force-device-scale-factor="))
    );
    assert_eq!(sb_args.last().map(String::as_str), Some("about:blank"));
    let cleaned = sanitize_url_for_persistence(
        "https://app.example/cb?code=secret123&tab=1#access_token=tok999",
        MAX_URL_BYTES,
    );
    assert!(
        !cleaned.contains("secret123") && !cleaned.contains("tok999") && !cleaned.contains('#')
    );
    assert!(cleaned.contains("tab=1"));

    // 4. Single popup adoption path (`P2-1`) + orphan target cleanup + artifact sandbox off-origin denial.
    let known_targets: std::collections::HashSet<String> =
        ["MAIN".to_owned()].into_iter().collect();
    assert_eq!(
        classify_popup_target(
            &json!({
                "method": "Target.targetCreated",
                "params": { "targetInfo": { "type": "page", "targetId": "POP1", "openerId": "MAIN", "url": "https://auth.example/login" } }
            }),
            &known_targets,
            false,
        ),
        PopupTargetAction::Adopt {
            opener_id: "MAIN".into(),
            target_id: "POP1".into(),
            url: "https://auth.example/login".into(),
        },
        "EE6: popup opened by a known tab must be adopted to preserve window.opener"
    );
    assert_eq!(
        classify_popup_target(
            &json!({
                "method": "Target.targetCreated",
                "params": { "targetInfo": { "type": "page", "targetId": "POP2", "openerId": "UNKNOWN" } }
            }),
            &known_targets,
            false,
        ),
        PopupTargetAction::Close("POP2".into()),
        "EE6: popup from an unknown opener must still be closed"
    );
    assert_eq!(
        classify_popup_target(
            &json!({
                "method": "Target.targetInfoChanged",
                "params": { "targetInfo": { "type": "page", "targetId": "NOOP1", "url": "https://popup.example/" } }
            }),
            &known_targets,
            false,
        ),
        PopupTargetAction::Close("NOOP1".into()),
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
    // GG4: unfocused address bar shows host only (plus non-default port); Show Full URL keeps full URL.
    assert_eq!(
        format_display_url("https://example.com/docs?q=1", false),
        "example.com"
    );
    assert_eq!(
        format_display_url("http://localhost:3000/app", false),
        "localhost:3000"
    );
    assert_eq!(
        format_display_url("https://example.com/", false),
        "example.com"
    );
    assert_eq!(
        format_display_url("https://example.com/docs?q=1", true),
        "https://example.com/docs?q=1"
    );
    // P3-8: suggestion rows keep host + path so distinct pages on the same host are distinguishable.
    // P3-10 / P3-18: typed missing browser engine error never displays a network-error page.
    let no_engine = BrowserNavError::no_browser_engine("https://example.com");
    assert_eq!(no_engine.heading, "Browser engine not found");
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
    let _serial = serial_browser_globals();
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
            ..BrowserPreferences::default()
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
        vcx.debug_bounds("browser-loading-bar").is_none(),
        "EE2: static 2px green browser-loading-bar must stay deleted"
    );
    assert!(
        vcx.debug_bounds("browser-blank-loading").is_some(),
        "EE1: brand-new tab first load shows plain page bg (no Loading… or raw URL)"
    );
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("browser-stop").is_none(),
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

    stop_inflight_navigation(&mut vcx);
    let _ = std::fs::remove_dir_all(&base);
}

#[gpui::test]
fn w1_w6_w10_real_chromium_pipe_no_debug_port_and_sandbox_denial(cx: &mut gpui::TestAppContext) {
    let _serial = serial_browser_globals();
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
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                    let n = stream.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        continue;
                    }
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
                            "Set-Cookie: sid=bp7ok; Path=/; Max-Age=3600; HttpOnly\r\nSet-Cookie: team=bp7ok; Domain=sage.localhost; Path=/whoami\r\n",
                            "<!doctype html><title>LoggedIn</title><script>localStorage.draft='1'</script>ok".to_owned(),
                        )
                    } else if path.starts_with("/draft") {
                        (
                            "",
                            "<!doctype html><script>document.title=localStorage.draft?'draft-kept':'draft-gone'</script>".to_owned(),
                        )
                    } else if path.starts_with("/whoami") {
                        let signed_in = req.lines().any(|l| {
                            l.to_ascii_lowercase().starts_with("cookie:") && l.contains("=bp7ok")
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
        if pane_ent.read_with(&vcx, |bp, _| bp.tab_title().as_deref() == Some("PipePage")) {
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
    let loaded_title = pane_ent.read_with(&vcx, |bp, _| bp.tab_title());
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
        if pane_ent.read_with(&vcx, |bp, _| bp.tab_title().as_deref() == Some("pg:hi[]")) {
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
        pane_ent.read_with(&vcx, |bp, _| bp.tab_title()),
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
            if pane_ent.read_with(vcx, |bp, _| bp.tab_title().as_deref() == Some(want)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let origin = format!("http://app.sage.localhost:{port}");
    pane_ent.update_in(&mut vcx, |bp, w, cx| {
        bp.load_url(format!("{origin}/login"), w, cx)
    });
    wait_title(&mut vcx, "LoggedIn");
    pane_ent.update_in(&mut vcx, |bp, w, cx| {
        bp.load_url(format!("{origin}/whoami"), w, cx)
    });
    wait_title(&mut vcx, "signed-in");
    assert_eq!(
        pane_ent.read_with(&vcx, |bp, _| bp.tab_title()),
        Some("signed-in".to_owned())
    );
    assert_eq!(
        sage_gpui::browser::clear_site_data_for_origin(&origin),
        Ok(())
    );
    pane_ent.update_in(&mut vcx, |bp, w, cx| {
        bp.load_url(format!("{origin}/whoami"), w, cx)
    });
    wait_title(&mut vcx, "signed-out");
    assert_eq!(
        pane_ent.read_with(&vcx, |bp, _| bp.tab_title()),
        Some("signed-out".to_owned()),
        "BP-7: clearing a site must clear its HttpOnly and parent domain cookies in real Chromium"
    );

    for (path, title) in [("login", "LoggedIn"), ("draft", "draft-kept")] {
        pane_ent.update_in(&mut vcx, |bp, w, cx| {
            bp.load_url(format!("{origin}/{path}"), w, cx)
        });
        wait_title(&mut vcx, title);
    }
    assert_eq!(
        pane_ent.read_with(&vcx, |bp, _| bp.tab_title()),
        Some("draft-kept".to_owned())
    );
    let hist = state.read_with(&vcx, |s, _| s.runtime.browsing_history());
    for n in 0..120 {
        hist.record_visit("browser-9", &format!("https://later.example/{n}"), None);
    }
    let everything = sage_gpui::browser::ClearBrowsingDataRequest {
        range: sage_gpui::browser::ClearTimeRange::AllTime,
        clear_history: false,
        clear_cookies: true,
        clear_cache: true,
    };
    let held_profile = bprof.with_file_name("held-by-another-window");
    std::fs::create_dir_all(&held_profile).unwrap();
    let held = std::fs::File::create(held_profile.join(".sage-browser-profile.lock")).unwrap();
    held.lock().unwrap();
    assert!(
        sage_gpui::browser::clear_browsing_data(&everything, &hist, &held_profile).is_err(),
        "a browser on a temporary profile must not stand in for the profile another window holds"
    );
    let cleared = sage_gpui::browser::clear_browsing_data(&everything, &hist, &bprof).unwrap();
    assert!(cleared.cookies_cleared && cleared.cache_cleared);
    pane_ent.update_in(&mut vcx, |bp, w, cx| {
        bp.load_url(format!("{origin}/draft"), w, cx)
    });
    wait_title(&mut vcx, "draft-gone");
    assert_eq!(
        pane_ent.read_with(&vcx, |bp, _| bp.tab_title()),
        Some("draft-gone".to_owned()),
        "clearing all site data must reach every site in the history"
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
        if sb_hits.load(Ordering::Relaxed) > 0
            && sb_vcx.debug_bounds("browser-live-frame").is_some()
        {
            std::thread::sleep(Duration::from_millis(600));
            sb_vcx.run_until_parked();
            sb_vcx.update(|w, cx| w.draw(cx).clear(cx));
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
        if sb_ent.read_with(&sb_vcx, |bp, _| bp.tab_title().as_deref() == Some("sb:ok")) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        sb_ent.read_with(&sb_vcx, |bp, _| bp.tab_title()),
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
    nav.start(1);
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

    // BB18 + P3-15: top-level JSON `"id"` ignores nested `"params":{"id":99}` and survives a
    // multi-byte UTF-8 character straddling the 4096-byte prefix slice boundary.
    assert_eq!(
        extract_top_level_cdp_id(br#"{"params":{"id":99},"id":42,"result":{}"#),
        Some(42)
    );
    assert_eq!(extract_top_level_cdp_id(br#"{"params":{"id":99}"#), None);
    let mut wide_utf8 = format!(r#"{{"id":77,"result":{{"text":"{}"}}}}"#, "a".repeat(4069));
    wide_utf8.insert(4095, 'é');
    let truncated_4096 = &wide_utf8.as_bytes()[..4096];
    assert!(std::str::from_utf8(truncated_4096).is_err());
    assert_eq!(
        extract_top_level_cdp_id(truncated_4096),
        Some(77),
        "P3-15: truncated 4096-byte prefix splitting 'é' must still parse top-level id"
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
    let _serial = serial_browser_globals();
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
    std::fs::create_dir_all(default_dir.join("File System")).unwrap();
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
    assert!(!default_dir.join("File System").exists());
    assert!(!default_dir.join("Cache").exists());

    hist.record_visit("browser-1", "https://delta.example/", Some("Delta"));
    let lock = std::fs::File::create(bprof.join(".sage-browser-profile.lock")).unwrap();
    lock.lock().unwrap();
    let failed = clear_browsing_data(
        &ClearBrowsingDataRequest {
            range: ClearTimeRange::AllTime,
            clear_history: true,
            clear_cookies: true,
            clear_cache: false,
        },
        &hist,
        &bprof,
    );
    assert!(failed.is_err());
    assert_eq!(
        hist.page(String::new(), None, 10).unwrap().visits.len(),
        1,
        "the history must stay when the rest could not be cleared"
    );
    drop(lock);
    hist.clear().unwrap();

    // 2b. P3-9 + P3-11: offline per-site clear returns Err (never fake success); history search & delete work.
    assert!(
        sage_gpui::browser::clear_site_data_for_origin("https://alpha.example").is_err(),
        "P3-9: clear_site_data_for_origin must return Err when browser engine is not running"
    );
    hist.record_visit("browser-1", "https://alpha.example/guide", Some("Guide"));
    hist.record_visit("browser-1", "https://beta.example/api", Some("API"));
    let guide_hits = hist.page("guide".into(), None, 10).expect("search guide");
    assert_eq!(guide_hits.visits.len(), 1);
    assert_eq!(hist.remove(vec![guide_hits.visits[0].id]).unwrap(), 1);
    assert!(
        hist.page("guide".into(), None, 10)
            .unwrap()
            .visits
            .is_empty()
    );
    assert_eq!(hist.page("api".into(), None, 10).unwrap().visits.len(), 1);

    // FF3 + FF5: navigation errors classify into clean Chrome-style error pages; raw CDP text never reaches toasts.
    for (raw, want_code) in [
        ("net::ERR_NAME_NOT_RESOLVED", "ERR_NAME_NOT_RESOLVED"),
        ("net::ERR_CONNECTION_REFUSED", "ERR_CONNECTION_REFUSED"),
        (
            "net::ERR_CERT_AUTHORITY_INVALID",
            "ERR_CERT_AUTHORITY_INVALID",
        ),
        ("CDP Page.navigate: pipe timeout", "ERR_TIMED_OUT"),
    ] {
        let nav_err =
            sage_gpui::browser::BrowserNavError::classify("https://down.example/path", raw);
        assert_eq!(nav_err.code, want_code);
        assert_eq!(nav_err.host, "down.example");
        assert!(!nav_err.detail.contains("CDP"));
    }
    let clean_toast =
        sage_gpui::browser::sanitize_browser_toast_error("CDP Page.navigate: pipe timeout");
    assert!(!clean_toast.contains("CDP") && !clean_toast.contains("pipe timeout"));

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
    // LL8: HTTPS hides the padlock at rest; focus the address bar to access the site-info icon.
    bp_ent.update_in(&mut bp_vcx, |bp, window, cx| {
        bp.focus_address_bar(window, cx);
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
    // `add_window_view` leaks its context until app quit, which keeps this test's browser tab and
    // shared Chromium host alive past the test; an owned context releases them at test end.
    let sv_win = cx.add_window(move |window, cx| {
        gpui_component::Root::new(
            cx.new(|cx| SettingsView::new(st_win, window, cx)),
            window,
            cx,
        )
    });
    let sv_vcx = &mut VisualTestContext::from_window(sv_win.into(), cx);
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
    stop_inflight_navigation(&mut bp_vcx);
    let _ = std::fs::remove_dir_all(&base);
}

#[gpui::test]
fn wave42_browser_parity_and_loading_contracts(cx: &mut gpui::TestAppContext) {
    let _serial = serial_browser_globals();
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use gpui_component::ActiveTheme as _;
    use sage_gpui::loading::{DelayedPhase, DelayedStatus, stepped_skeleton_opacity};
    use sage_gpui::theme::{apply_sage_theme, reset_appearance_tokens, sync_appearance_tokens};
    use sage_workbench_store::{UiAppearance, UiTheme};
    use std::time::Duration;

    cx.update(gpui_component::init);
    cx.background_executor.allow_parking();

    // EE5: physical-pixel sharp rendering at HiDPI scale 1.5 and zoom 75%.
    let phys = compute_physical_browser_viewport(true, (1024, 720), Some((1000.0, 800.0)), 75, 1.5);
    assert_eq!((phys.css_width, phys.css_height), (1333, 1067));
    assert!((phys.device_scale - 1.125).abs() < 1e-6);
    assert_eq!((phys.physical_width, phys.physical_height), (1500, 1200));

    // EE3: address-bar/input selection stays neutral blue-slate (NOT green) even with green accent.
    let mut green_app = UiAppearance::default();
    green_app.dark_theme.accent = "#22C55E".into();
    green_app.light_theme.accent = "#22C55E".into();
    sync_appearance_tokens(&green_app);
    for ui_theme in [UiTheme::Dark, UiTheme::Light] {
        let sel = cx.update(|cx| {
            apply_sage_theme(ui_theme, None, cx);
            cx.theme().colors.selection
        });
        assert!(
            (sel.h - 214.0 / 360.0).abs() < 0.05,
            "EE3: {ui_theme:?} text selection must be neutral blue-slate, not accent green (h={})",
            sel.h * 360.0
        );
    }
    reset_appearance_tokens();

    // EE7a (loading-states-spec.md): 300ms delay suppresses fast loads, 8s shows slow message, stepped skeleton.
    assert_eq!(
        DelayedStatus::phase(Duration::from_millis(299)),
        DelayedPhase::Hidden
    );
    assert_eq!(
        DelayedStatus::label(Duration::from_millis(120), "Working…", "Still…"),
        None
    );
    assert_eq!(
        DelayedStatus::label(Duration::from_millis(300), "Working…", "Still…"),
        Some("Working…")
    );
    assert_eq!(
        DelayedStatus::label(Duration::from_secs(8), "Working…", "Still…"),
        Some("Still…")
    );
    let s0 = stepped_skeleton_opacity(0.0);
    let s_mid = stepped_skeleton_opacity(0.5);
    assert!((s0 - 1.0).abs() < 1e-4 && (s_mid - 0.55).abs() < 1e-4);

    // EE6 + EE8 + EE9 + EE7a (progress toast, NTP no false empty state, error != loading, resize prepaint).
    let base = std::env::temp_dir().join(format!("sage-w42-parity-{}", uuid::Uuid::new_v4()));
    let profile = base.join("profile");
    std::fs::create_dir_all(&profile).unwrap();
    let rt = BackendRuntime::open_in(profile).expect("runtime");
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));

    // EE6: popup tab inserts directly next to opener while keeping opener tab intact.
    let t1 = state.update(cx, |s, cx| s.open_new_browser_tab(None, cx).unwrap());
    let t2 = state.update(cx, |s, cx| s.open_new_browser_tab(None, cx).unwrap());
    let pop = state.update(cx, |s, cx| {
        s.open_browser_tab_after(
            Some(t1),
            None,
            Some("https://oauth.example/login".into()),
            cx,
        )
        .unwrap()
    });
    let order: Vec<u64> = state.read_with(cx, |s, _| s.browser_tabs.iter().map(|t| t.id).collect());
    assert_eq!(
        order,
        vec![t1, pop, t2],
        "EE6: popup tab must open immediately after opener"
    );

    // EE7a contract test #4: progress toast stays in_progress until finish_progress_toast completes it.
    let toast_id = state.update(cx, |s, cx| s.push_progress_toast("Checking…", cx));
    assert!(state.read_with(cx, |s, _| {
        s.toasts.iter().any(|t| t.id == toast_id && t.in_progress)
    }));
    state.update(cx, |s, cx| {
        s.finish_progress_toast(toast_id, "Done", false, cx)
    });
    assert!(
        state.read_with(cx, |s, _| s
            .toasts
            .iter()
            .any(|t| t.id == toast_id && !t.in_progress && t.message == "Done")),
        "EE7a: progress toast must stay until completed and then transition to finished toast"
    );

    // EE9: valid PNG admitted & persisted in browsing-history.db v2; non-PNG rejected.
    let tiny_png: Vec<u8> = STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=")
        .expect("valid 1x1 PNG fixture");
    let data_url = format!("data:image/png;base64,{}", STANDARD.encode(&tiny_png));
    assert_eq!(
        decode_admitted_favicon_data_url(&data_url).as_deref(),
        Some(tiny_png.as_slice())
    );
    assert_eq!(
        decode_admitted_favicon_data_url("data:image/png;base64,bm90LXBuZw=="),
        None
    );
    let hist = rt.browsing_history();
    assert!(hist.record_visit("tab-1", "https://wiki.example/page", Some("Wiki Page"),));
    assert!(hist.record_favicon("https://wiki.example", &tiny_png));
    let persisted = hist.load_favicons().expect("load persisted favicons");
    assert!(
        persisted
            .iter()
            .any(|(o, b)| o == "https://wiki.example" && b == &tiny_png)
    );

    // EE8 + EE7a (#3 error != loading + NTP no false empty state on initial render).
    let (bp_ent, bp_win) = {
        let mut holder = None;
        let w = cx.add_window(|window, cx| {
            let p = cx.new(|cx| BrowserPane::new_for_tab(state.clone(), t1, window, cx));
            holder = Some(p.clone());
            gpui_component::Root::new(p, window, cx)
        });
        (holder.unwrap(), w)
    };
    let mut vcx = VisualTestContext::from_window(bp_win.into(), cx);
    let svg = vcx.update(|_, cx| cx.svg_renderer());
    assert!(cache_favicon_png(
        "https://wiki.example/page",
        &tiny_png,
        &svg
    ));
    // P2-3: re-caching identical bytes for the same origin succeeds without re-decoding.
    assert!(cache_favicon_png(
        "https://wiki.example/other",
        &tiny_png,
        &svg
    ));
    // GG1: empty query returns recent history suggestions for focused search boxes.
    assert!(
        !query_history_suggestions(&hist, "").is_empty(),
        "GG1: empty query must return recent history suggestions"
    );
    // P3-8: deleting a visit removes its orphaned favicon; oversized (>64px) PNGs are rejected.
    let mut big_png = tiny_png.clone();
    big_png[16..20].copy_from_slice(&128u32.to_be_bytes());
    big_png[20..24].copy_from_slice(&128u32.to_be_bytes());
    assert!(
        !cache_favicon_png("https://big.example/", &big_png, &svg),
        "P3-8: favicons > 64px must be rejected"
    );
    let _ = hist.remove_favicon("https://wiki.example");
    assert!(
        hist.load_favicons()
            .expect("favicons")
            .iter()
            .all(|(o, _)| o != "https://wiki.example"),
        "P3-8: remove_favicon must delete origin row"
    );

    // EE8: window resize updates measured desktop viewport via prepaint without any state change.
    let wh = vcx.update(|w, _| w.window_handle());
    vcx.simulate_window_resize(wh, gpui::size(gpui::px(900.0), gpui::px(700.0)));
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.run_until_parked();
    let vp1 = bp_ent.read_with(&vcx, |bp, _| bp.synced_desktop_viewport());
    vcx.simulate_window_resize(wh, gpui::size(gpui::px(640.0), gpui::px(520.0)));
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.run_until_parked();
    let vp2 = bp_ent.read_with(&vcx, |bp, _| bp.synced_desktop_viewport());
    assert!(
        vp1.is_some() && vp2.is_some() && vp1 != vp2,
        "EE8: resizing pane must update desktop viewport via prepaint ({vp1:?} -> {vp2:?})"
    );

    // EE7a contract test #3: error surface renders browser-error-page, distinct from browser-blank-loading.
    bp_ent.update_in(&mut vcx, |bp, window, cx| {
        bp.load_url("file:///C:/blocked.html".into(), window, cx);
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("browser-error-page").is_some()
            && vcx.debug_bounds("browser-blank-loading").is_none(),
        "EE7a/FF5: error surface must render distinct error page, never loading state"
    );
    assert_eq!(
        bp_ent.read_with(&vcx, |bp, _| bp.tab_title()).as_deref(),
        Some("This site can't be reached"),
        "GG5: error page tab title must match heading"
    );

    // II1 + JJ1: floating Find overlay never resizes preview height, and Escape returns focus so Ctrl+F reopens.
    let preview_before = vcx
        .debug_bounds("browser-error-page")
        .expect("preview before find");
    bp_ent.update_in(&mut vcx, |bp, window, cx| bp.open_find_bar(window, cx));
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("browser-find-bar").is_some(),
        "II1: Find bar must open on BrowserFindInPage"
    );
    let preview_open = vcx
        .debug_bounds("browser-error-page")
        .expect("preview during find");
    assert_eq!(
        preview_before.size.height, preview_open.size.height,
        "JJ1: opening floating Find overlay must never resize preview height"
    );
    vcx.simulate_keystrokes("escape");
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("browser-find-bar").is_none(),
        "II1: Escape must close Find bar"
    );
    let preview_after = vcx
        .debug_bounds("browser-error-page")
        .expect("preview after find");
    assert_eq!(
        preview_before.size.height, preview_after.size.height,
        "JJ1: closing floating Find overlay must never resize preview height"
    );
    vcx.dispatch_action(sage_gpui::browser::BrowserFindInPage);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("browser-find-bar").is_some(),
        "II1: after Escape closes Find, focus must return to BrowserPane so Ctrl+F reopens Find"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[gpui::test]
fn bp8_downloads_staging_sanitization_dangerous_unc_caps_and_popover_contracts(
    cx: &mut gpui::TestAppContext,
) {
    let _serial = serial_browser_globals();
    use gpui::{AppContext as _, VisualTestContext};
    use gpui_component::Root;
    use sage_gpui::browser::{
        BrowserPane, DownloadRowState, OmniboxDecision, browser_downloads_snapshot,
        cancel_download, clear_finished_downloads, complete_save_as_download,
        discard_dangerous_download, handle_cdp_download_event, keep_dangerous_download,
        open_download, resolve_omnibox_input, retry_download, sync_download_preferences,
        take_download_toasts,
    };

    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    for row in browser_downloads_snapshot() {
        let _ = cancel_download(row.id);
    }
    let _ = clear_finished_downloads();
    let _ = take_download_toasts();

    let base = std::env::temp_dir().join(format!("sage-bp8-dl-{}", uuid::Uuid::new_v4()));
    let dest_dir = base.join("Downloads");
    std::fs::create_dir_all(&dest_dir).unwrap();
    let wait_row = |name: &str, want: DownloadRowState| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Some(row) = browser_downloads_snapshot()
                .into_iter()
                .find(|r| r.file_name == name && r.state == want)
            {
                return row;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for {name} -> {want:?}; rows={:?}",
                browser_downloads_snapshot()
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };

    // P1-1 & KK2: rendering a non-sandbox BrowserPane 20 times with no downloads creates 0 probe
    // files in dest_dir and reserves no downloads button (browser-downloads-trigger == None).
    let profile = base.join("profile");
    std::fs::create_dir_all(&profile).unwrap();
    let rt = BackendRuntime::open_in(profile).unwrap();
    let staging = rt.browser_profile_dir().join("downloads-staging");
    let prefs = rt
        .settings()
        .set_browser_preferences(BrowserPreferences {
            download_dir: Some(dest_dir.display().to_string()),
            ask_download: false,
            ..BrowserPreferences::default()
        })
        .expect("persist test download_dir");
    sync_download_preferences(&prefs);
    let state = cx.new(|_| WorkbenchState::new(rt));
    let mut bp_slot: Option<gpui::Entity<BrowserPane>> = None;
    let win = cx.add_window(|window, cx| {
        let bp = cx.new(|cx| BrowserPane::new_for_tab(state.clone(), 1, window, cx));
        bp_slot = Some(bp.clone());
        Root::new(bp, window, cx)
    });
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    for _ in 0..20 {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    }
    let dir_entries: Vec<_> = std::fs::read_dir(&dest_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .collect();
    assert!(
        dir_entries.is_empty(),
        "P1-1: idle renders must NEVER create write-probe files in Downloads ({dir_entries:?})"
    );
    assert!(
        vcx.debug_bounds("browser-downloads-trigger").is_none(),
        "KK2: toolbar downloads trigger must mount None (0 px) when idle"
    );
    // KK2 & KK3: Download and RotateCcw SVG assets must be embedded and non-empty.
    for icon in [
        gpui_kit_assets::IconName::Download,
        gpui_kit_assets::IconName::RotateCcw,
    ] {
        let bytes = gpui::AssetSource::load(
            &sage_gpui::theme_icons::SageAssets,
            gpui_component::IconNamed::path(icon).as_ref(),
        )
        .expect("asset load")
        .expect("asset present");
        assert!(
            !bytes.is_empty(),
            "KK2/KK3: icon {icon:?} must be non-empty"
        );
    }
    // KK7: encoded https URLs with consecutive percent-escapes navigate; env-var paths refused.
    for (raw, expect_nav) in [
        (
            "https://httpbin.org/response-headers?Content-Disposition=attachment%3B%20filename%3Dsage-test.txt",
            true,
        ),
        ("https://example.com/a%2F%2Fb?q=%E2%9C%93", true),
        ("%APPDATA%\\Sage\\x", false),
        ("%USERPROFILE%\\Downloads", false),
    ] {
        let dec = resolve_omnibox_input(raw, None, sage_workbench_store::SearchEngine::Google);
        assert_eq!(
            matches!(dec, OmniboxDecision::Navigate(_)),
            expect_nav,
            "KK7: input {raw:?} got {dec:?}"
        );
    }

    // P3-14: Find-in-page badge text table contract.
    for (active, total, capped, error, want) in [
        (1, 3, false, false, "1 of 3"),
        (1, 1000, true, false, "1 of 1000+"),
        (0, 0, false, false, "No results"),
        (0, 0, false, true, "Search unavailable"),
    ] {
        assert_eq!(
            sage_gpui::browser::format_find_badge(active, total, capped, error),
            want,
            "P3-14: find badge contract failed for ({active},{total},{capped},{error})"
        );
    }
    // KK10: typing in address bar on a loaded page then blurring preserves the in-progress text
    // (does not revert to "example.com"), so refocus + Enter submits the typed text; Escape reverts
    // back to the committed URL so Enter does not submit the discarded draft.
    let bp_ent = bp_slot.expect("BrowserPane mounted");
    bp_ent.update_in(&mut vcx, |bp, window, cx| {
        bp.load_url("https://example.com/".into(), window, cx);
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let url_bar = vcx
        .debug_bounds("browser-url-bar")
        .expect("browser-url-bar bounds")
        .center();
    vcx.simulate_click(url_bar, gpui::Modifiers::none());
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.simulate_input("file:///C:/draft");
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let sec_btn = vcx
        .debug_bounds("browser-url-security")
        .expect("browser-url-security bounds")
        .center();
    vcx.simulate_click(sec_btn, gpui::Modifiers::none());
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    bp_ent.update_in(&mut vcx, |bp, window, cx| bp.focus_address_bar(window, cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let toasts_1: Vec<_> = state.read_with(&vcx, |s, _| {
        s.toasts.iter().map(|t| t.message.clone()).collect()
    });
    assert!(
        toasts_1.last().is_some_and(|m| m.contains("Local files")),
        "KK10: blurring address bar must keep typed text so refocus + Enter submits it; toasts={toasts_1:?}"
    );
    bp_ent.update_in(&mut vcx, |bp, window, cx| bp.focus_address_bar(window, cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.simulate_input("file:///C:/revert");
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert_eq!(
        bp_ent.read_with(&vcx, |bp, _| bp.current_url().map(str::to_owned)),
        Some("https://example.com/".to_owned()),
        "KK10: Escape must revert draft to committed URL so Enter reloads https://example.com/"
    );
    assert_eq!(
        state.read_with(&vcx, |s, _| s.toasts.len()),
        toasts_1.len(),
        "KK10: Enter after Escape must not re-submit file:///C:/revert"
    );

    // Synthetic CDP download events resolve staged files in the live host's staging dir, which the
    // host launched by `load_url` above configures when its launch completes.
    let host_deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !shared_host_is_alive() {
        assert!(
            std::time::Instant::now() < host_deadline,
            "BP-8 setup: load_url must launch the shared host that owns download staging"
        );
        vcx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // 1. Safe download with traversal name lands sanitized in dest_dir; pre-created file is never
    // overwritten (P2-1 move_without_replacing via crate worker).
    std::fs::write(dest_dir.join("preexisting.txt"), "keep-me").unwrap();
    for (idx, (guid, fname, body)) in [
        ("g-safe-1", "../../evil name.txt", "hello-1"),
        ("g-safe-2", "../../evil name.txt", "hello-2"),
        ("g-noclobber", "preexisting.txt", "new-body"),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(handle_cdp_download_event(&serde_json::json!({
            "method": "Browser.downloadWillBegin",
            "params": { "guid": guid, "url": format!("http://127.0.0.1:{}/dl", 9001 + idx), "suggestedFilename": fname }
        })));
        std::fs::write(staging.join(guid), body).unwrap();
        assert!(handle_cdp_download_event(&serde_json::json!({
            "method": "Browser.downloadProgress",
            "params": { "guid": guid, "receivedBytes": body.len(), "totalBytes": body.len(), "state": "completed" }
        })));
    }
    let _ = wait_row("evil name.txt", DownloadRowState::Completed);
    let _ = wait_row("preexisting (1).txt", DownloadRowState::Completed);
    let wait_dup = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !dest_dir.join("evil name (1).txt").is_file() {
        assert!(
            std::time::Instant::now() < wait_dup,
            "second file publish timed out"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(
        std::fs::read_to_string(dest_dir.join("evil name.txt")).unwrap(),
        "hello-1",
        "BP-8: /dl must land sanitized without traversal"
    );
    assert_eq!(
        std::fs::read_to_string(dest_dir.join("evil name (1).txt")).unwrap(),
        "hello-2",
        "BP-8: duplicate filename must get unique suffix instead of overwriting"
    );
    assert_eq!(
        std::fs::read_to_string(dest_dir.join("preexisting.txt")).unwrap(),
        "keep-me",
        "P2-1: existing destination file must NEVER be overwritten"
    );
    assert_eq!(
        std::fs::read_to_string(dest_dir.join("preexisting (1).txt")).unwrap(),
        "new-body",
        "P2-1: non-clobbering move lands beside pre-existing file"
    );
    assert!(!staging.join("g-safe-1").exists());

    // 2. Dangerous .exe stays in staging awaiting Keep/Discard, never auto-opens, and Discard deletes it.
    handle_cdp_download_event(&serde_json::json!({
        "method": "Browser.downloadWillBegin",
        "params": { "guid": "g-exe-1", "url": "http://127.0.0.1/dl.exe", "suggestedFilename": "setup.exe" }
    }));
    std::fs::write(staging.join("g-exe-1"), b"MZ").unwrap();
    handle_cdp_download_event(&serde_json::json!({
        "method": "Browser.downloadProgress",
        "params": { "guid": "g-exe-1", "receivedBytes": 2, "totalBytes": 2, "state": "completed" }
    }));
    let exe_row = browser_downloads_snapshot()
        .into_iter()
        .find(|r| r.file_name == "setup.exe")
        .expect("dangerous row present");
    assert_eq!(exe_row.state, DownloadRowState::AwaitingDangerousDecision);
    assert!(
        !dest_dir.join("setup.exe").exists(),
        "BP-8: dangerous file must stay in staging"
    );
    assert!(open_download(exe_row.id).is_err());
    assert!(discard_dangerous_download(exe_row.id));
    let wait_unlink = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while staging.join("g-exe-1").exists() {
        assert!(
            std::time::Instant::now() < wait_unlink,
            "BP-8: Discard must delete staged dangerous file"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    // Second .exe with Keep moves into dest_dir, but open_download still blocks executables.
    handle_cdp_download_event(&serde_json::json!({
        "method": "Browser.downloadWillBegin",
        "params": { "guid": "g-exe-2", "url": "http://127.0.0.1/dl.exe", "suggestedFilename": "tool.exe" }
    }));
    std::fs::write(staging.join("g-exe-2"), b"MZ").unwrap();
    handle_cdp_download_event(&serde_json::json!({
        "method": "Browser.downloadProgress",
        "params": { "guid": "g-exe-2", "receivedBytes": 2, "totalBytes": 2, "state": "completed" }
    }));
    let keep_id = browser_downloads_snapshot()
        .into_iter()
        .find(|r| r.file_name == "tool.exe")
        .unwrap()
        .id;
    keep_dangerous_download(keep_id).expect("Keep schedules dangerous file move");
    let wait_keep = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let kept = loop {
        if let Some(path) = browser_downloads_snapshot()
            .into_iter()
            .find(|r| r.id == keep_id && r.state == DownloadRowState::Completed)
            .and_then(|r| r.final_path)
        {
            break path;
        }
        assert!(std::time::Instant::now() < wait_keep, "Keep move timed out");
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert!(kept.is_file());
    assert!(
        open_download(keep_id).is_err(),
        "BP-8: executables must never open via Open action"
    );

    // 3. UNC destination is refused both in complete_save_as_download and configured download_dir.
    assert!(
        complete_save_as_download(keep_id, std::path::Path::new(r"\\server\share\x.txt")).is_err()
    );
    sync_download_preferences(&BrowserPreferences {
        download_dir: Some(r"\\server\share\downloads".to_owned()),
        ask_download: false,
        ..BrowserPreferences::default()
    });
    handle_cdp_download_event(&serde_json::json!({
        "method": "Browser.downloadWillBegin",
        "params": { "guid": "g-unc", "url": "http://127.0.0.1:9004/dl", "suggestedFilename": "unc.txt" }
    }));
    std::fs::write(staging.join("g-unc"), b"x").unwrap();
    handle_cdp_download_event(&serde_json::json!({
        "method": "Browser.downloadProgress",
        "params": { "guid": "g-unc", "receivedBytes": 1, "totalBytes": 1, "state": "completed" }
    }));
    let unc_row = wait_row("unc.txt", DownloadRowState::Error);
    assert_eq!(
        unc_row.state,
        DownloadRowState::Error,
        "BP-8: UNC download folder must fail closed"
    );

    // 4. Toolbar button mounts when entries exist, and clicking opens Downloads popover.
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let trigger = vcx
        .debug_bounds("browser-downloads-trigger")
        .expect("BP-8: toolbar downloads button must appear when downloads exist");
    vcx.simulate_click(trigger.center(), gpui::Modifiers::none());
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("browser-downloads-popover").is_some(),
        "BP-8: clicking downloads button must open Downloads popover"
    );

    // 5. P2-1/P3-3: failed publish keeps staged file intact so Retry succeeds after fixing folder.
    let _ = take_download_toasts();
    sync_download_preferences(&BrowserPreferences {
        download_dir: Some(r"\\server\share\blocked".to_owned()),
        ask_download: false,
        ..BrowserPreferences::default()
    });
    handle_cdp_download_event(&serde_json::json!({
        "method": "Browser.downloadWillBegin",
        "params": { "guid": "g-retry-1", "url": "http://127.0.0.1:9101/r", "suggestedFilename": "retry.txt" }
    }));
    std::fs::write(staging.join("g-retry-1"), b"retry-body").unwrap();
    handle_cdp_download_event(&serde_json::json!({
        "method": "Browser.downloadProgress",
        "params": { "guid": "g-retry-1", "receivedBytes": 10, "totalBytes": 10, "state": "completed" }
    }));
    let failed_row = wait_row("retry.txt", DownloadRowState::Error);
    assert!(
        failed_row.retryable,
        "P2-1/P3-3: failed row must stay retryable"
    );
    assert!(
        staging.join("g-retry-1").is_file(),
        "P2-1/P3-3: staged file must survive publish failure"
    );
    sync_download_preferences(&BrowserPreferences {
        download_dir: Some(dest_dir.display().to_string()),
        ask_download: false,
        ..BrowserPreferences::default()
    });
    retry_download(failed_row.id).expect("retry failed download");
    let _ = wait_row("retry.txt", DownloadRowState::Completed);
    assert_eq!(
        std::fs::read_to_string(dest_dir.join("retry.txt")).unwrap(),
        "retry-body"
    );

    // 5b. P3-2: canceling a download clears error/retryable and emits zero error toasts.
    let _ = take_download_toasts();
    handle_cdp_download_event(&serde_json::json!({
        "method": "Browser.downloadWillBegin",
        "params": { "guid": "g-cancel-1", "frameId": "tab-c", "url": "http://127.0.0.1:9102/c", "suggestedFilename": "cancel.bin" }
    }));
    let c_row = wait_row("cancel.bin", DownloadRowState::InProgress);
    assert!(cancel_download(c_row.id), "P3-2: cancel must succeed");
    let canceled = wait_row("cancel.bin", DownloadRowState::Canceled);
    assert!(!canceled.retryable && canceled.error.is_none());
    assert!(
        take_download_toasts().is_empty(),
        "P3-2: user cancel must not push an error toast"
    );

    // 6. P3-14/P3-15: auto-download burst throttle per (tab, origin) + opaque origin isolation.
    for row in browser_downloads_snapshot() {
        let _ = cancel_download(row.id);
    }
    let _ = clear_finished_downloads();
    let _ = take_download_toasts();
    for i in 0..3 {
        handle_cdp_download_event(&serde_json::json!({
            "method": "Browser.downloadWillBegin",
            "params": { "guid": format!("g-burst-{i}"), "frameId": "tab-b", "url": "http://127.0.0.1:9200/auto", "suggestedFilename": format!("b{i}.bin") }
        }));
    }
    let burst_toasts = take_download_toasts();
    assert!(
        burst_toasts
            .iter()
            .any(|(m, err)| *err && m.contains("automatic downloads")),
        "P3-14: 3rd unprompted download from same origin in 2s must be throttled: {burst_toasts:?}"
    );
    // P3-15: opaque (data:/blob:) downloads from a DIFFERENT tab do not share tab-b's bucket.
    handle_cdp_download_event(&serde_json::json!({
        "method": "Browser.downloadWillBegin",
        "params": { "guid": "g-opaque-other", "frameId": "tab-other", "url": "data:text/plain,hi", "suggestedFilename": "other.txt" }
    }));
    assert!(
        take_download_toasts().is_empty(),
        "P3-15: another tab's opaque download must not inherit tab-b's burst throttle"
    );
    for row in browser_downloads_snapshot() {
        let _ = cancel_download(row.id);
    }
    let _ = clear_finished_downloads();
    let _ = take_download_toasts();
    for i in 0..9 {
        handle_cdp_download_event(&serde_json::json!({
            "method": "Browser.downloadWillBegin",
            "params": { "guid": format!("g-cap-{i}"), "url": format!("http://127.0.0.1:{}/dl", 9300 + i), "suggestedFilename": format!("f{i}.bin") }
        }));
    }
    let toasts = take_download_toasts();
    assert!(
        toasts.iter().any(|(m, err)| *err && m.contains("8 active")),
        "BP-8: 9th concurrent download must emit limit toast: {toasts:?}"
    );
    for row in browser_downloads_snapshot() {
        let _ = cancel_download(row.id);
    }
    let _ = clear_finished_downloads();
    stop_inflight_navigation(&mut vcx);
    let _ = std::fs::remove_dir_all(&base);
}

#[gpui::test]
fn bp8_real_chromium_downloads_e2e(cx: &mut gpui::TestAppContext) {
    let _serial = serial_browser_globals();
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use std::thread;
    use std::time::{Duration, Instant};

    use gpui::{AppContext as _, VisualTestContext};
    use gpui_component::Root;
    use sage_gpui::browser::{
        BrowserPane, DownloadRowState, browser_downloads_snapshot, cancel_download,
        clear_finished_downloads, discard_dangerous_download, sync_download_preferences,
    };
    use sage_gpui::theme::DarkThemePreset;
    use sage_workbench_store::UiTheme;

    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    for row in browser_downloads_snapshot() {
        let _ = cancel_download(row.id);
    }
    let _ = clear_finished_downloads();

    let base =
        std::env::temp_dir().join(format!("sage-bp8-live-chromium-{}", uuid::Uuid::new_v4()));
    let profile = base.join("profile");
    let dest_dir = base.join("Downloads");
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::create_dir_all(&dest_dir).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local download server");
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);
    let srv = thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                if req.starts_with("GET /no-content ") {
                    let _ =
                        stream.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
                    continue;
                }
                let (ct, extra, body) = if req.starts_with("GET /dl.exe ") {
                    (
                        "application/octet-stream",
                        "Content-Disposition: attachment; filename=\"evil.exe\"\r\n",
                        "MZ90",
                    )
                } else if req.starts_with("GET /dl ") {
                    (
                        "text/plain",
                        "Content-Disposition: attachment; filename=\"../../evil name.txt\"\r\n",
                        "hello-world",
                    )
                } else if req.starts_with("GET /emptied ") {
                    (
                        "text/html",
                        "",
                        "<html><head><title>Emptied</title></head><body onload=\"setTimeout(()=>location='about:blank',500)\"></body></html>",
                    )
                } else if req.starts_with("GET /moving ") {
                    (
                        "text/html",
                        "",
                        "<html><head><title>Moving</title></head><body onload=\"setTimeout(()=>history.pushState(0,'','#moved'),500)\"></body></html>",
                    )
                } else if req.starts_with("GET /prev ") {
                    (
                        "text/html",
                        "",
                        "<html><head><title>Prev Page</title></head><body>P</body></html>",
                    )
                } else if req.starts_with("GET /page-a ") {
                    (
                        "text/html",
                        "",
                        "<html><head><title>Page A</title></head><body>A</body></html>",
                    )
                } else {
                    (
                        "text/html",
                        "",
                        "<html><body><a id=a href=/dl>dl</a><a id=b href=/dl.exe>exe</a></body></html>",
                    )
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            } else {
                thread::sleep(Duration::from_millis(10));
            }
        }
    });

    let rt = BackendRuntime::open_in(profile).unwrap();
    let prefs = rt
        .settings()
        .set_browser_preferences(BrowserPreferences {
            download_dir: Some(dest_dir.display().to_string()),
            ask_download: false,
            ..BrowserPreferences::default()
        })
        .unwrap();
    sync_download_preferences(&prefs);
    let state = cx.new(|_| WorkbenchState::new(rt));
    let mut bp_slot: Option<gpui::Entity<BrowserPane>> = None;
    let win = cx.add_window(|window, cx| {
        let bp = cx.new(|cx| BrowserPane::new_for_tab(state.clone(), 1, window, cx));
        bp_slot = Some(bp.clone());
        Root::new(bp, window, cx)
    });
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    let bp = bp_slot.unwrap();
    // KK8 + KK9: navigate /prev -> /page-a -> /dl; download keeps /page-a committed (no ERR_ABORTED)
    // and Back lands on /prev with matching URL and title.
    let wait_title = |vcx: &mut VisualTestContext, bp: &gpui::Entity<BrowserPane>, want: &str| {
        let dl = Instant::now() + Duration::from_secs(15);
        while Instant::now() < dl {
            vcx.run_until_parked();
            vcx.update(|w, cx| w.draw(cx).clear(cx));
            if bp.read_with(vcx, |b, _| b.tab_title()).as_deref() == Some(want) {
                return;
            }
            thread::sleep(Duration::from_millis(60));
        }
        panic!("timed out waiting for tab_title == {want:?}");
    };
    let unanswered = format!("http://127.0.0.1:{port}/no-content");
    bp.update_in(&mut vcx, |bp, window, cx| {
        bp.load_url(unanswered.clone(), window, cx);
    });
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until {
        thread::sleep(Duration::from_millis(60));
        vcx.run_until_parked();
        assert_eq!(
            bp.read_with(&vcx, |b, _| b.current_url().map(str::to_owned)),
            Some(unanswered.clone()),
            "the first empty page of a browser must not replace the address"
        );
    }
    bp.update_in(&mut vcx, |bp, window, cx| {
        bp.load_url(format!("http://127.0.0.1:{port}/emptied"), window, cx);
    });
    wait_title(&mut vcx, &bp, "Emptied");
    let deadline = Instant::now() + Duration::from_secs(15);
    while bp.read_with(&vcx, |b, _| b.tab_title()).as_deref() == Some("Emptied") {
        assert!(Instant::now() < deadline, "the page never emptied itself");
        thread::sleep(Duration::from_millis(60));
        vcx.run_until_parked();
    }
    assert_eq!(
        bp.read_with(&vcx, |b, _| b.current_url().map(str::to_owned)),
        Some("about:blank".to_owned()),
        "a page that empties itself must not keep its old address"
    );
    bp.update_in(&mut vcx, |bp, window, cx| {
        bp.load_url(format!("http://127.0.0.1:{port}/emptied"), window, cx);
    });
    wait_title(&mut vcx, &bp, "Emptied");
    bp.update(&mut vcx, |bp, cx| {
        bp.set_visible(false, cx);
        bp.set_frozen(true, cx);
    });
    thread::sleep(Duration::from_secs(1));
    state.update(&mut vcx, |s, cx| {
        s.set_theme_and_preset(UiTheme::Light, DarkThemePreset::Original, None, cx);
    });
    vcx.run_until_parked();
    thread::sleep(Duration::from_secs(1));
    bp.update(&mut vcx, |bp, cx| {
        bp.set_visible(true, cx);
        bp.set_frozen(false, cx);
    });
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        thread::sleep(Duration::from_millis(60));
        vcx.run_until_parked();
    }
    assert_eq!(
        bp.read_with(&vcx, |b, _| b.current_url().map(str::to_owned)),
        Some("about:blank".to_owned()),
        "a page that emptied itself in the background must not keep its old address"
    );
    bp.update_in(&mut vcx, |bp, window, cx| {
        bp.load_url(format!("http://127.0.0.1:{port}/moving"), window, cx);
    });
    wait_title(&mut vcx, &bp, "Moving");
    thread::sleep(Duration::from_secs(1));
    let next = format!("http://127.0.0.1:{port}/page-a");
    bp.update_in(&mut vcx, |bp, window, cx| {
        bp.load_url(next.clone(), window, cx);
    });
    thread::sleep(Duration::from_secs(1));
    wait_title(&mut vcx, &bp, "Page A");
    assert_eq!(
        bp.read_with(&vcx, |b, _| b.current_url().map(str::to_owned)),
        Some(next),
        "an address change of the page before must not replace the new address"
    );
    bp.update_in(&mut vcx, |bp, window, cx| {
        bp.load_url(format!("http://127.0.0.1:{port}/prev"), window, cx);
    });
    wait_title(&mut vcx, &bp, "Prev Page");
    bp.update_in(&mut vcx, |bp, window, cx| {
        bp.load_url(format!("http://127.0.0.1:{port}/page-a"), window, cx);
    });
    wait_title(&mut vcx, &bp, "Page A");
    bp.update_in(&mut vcx, |bp, window, cx| {
        bp.load_url(format!("http://127.0.0.1:{port}/dl"), window, cx);
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut completed_row = None;
    while Instant::now() < deadline {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        if let Some(row) = browser_downloads_snapshot().into_iter().find(|r| {
            r.state == DownloadRowState::Completed && r.file_name.ends_with("evil name.txt")
        }) {
            completed_row = Some(row);
            break;
        }
        thread::sleep(Duration::from_millis(80));
    }
    let completed = completed_row.unwrap_or_else(|| {
        let entries: Vec<_> = std::fs::read_dir(&dest_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        panic!(
            "BP-8 E2E: /dl did not complete; snapshot={:?}, toasts={:?}, dest_dir={entries:?}",
            browser_downloads_snapshot(),
            sage_gpui::browser::take_download_toasts(),
        );
    });
    let final_path = completed
        .final_path
        .as_deref()
        .map(std::path::PathBuf::from)
        .expect("BP-8 E2E: completed download must carry final_path");
    assert!(
        !completed.file_name.contains('/') && !completed.file_name.contains('\\'),
        "BP-8 E2E: sanitized filename must not contain path separators: {:?}",
        completed.file_name
    );
    assert_eq!(
        std::fs::canonicalize(&final_path)
            .ok()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf)),
        std::fs::canonicalize(&dest_dir).ok(),
        "BP-8 E2E: downloaded file must stay strictly inside dest_dir ({final_path:?})"
    );
    assert!(
        !std::env::temp_dir().join("evil name.txt").exists(),
        "BP-8 E2E: traversal payload must not escape dest_dir into parent temp_dir"
    );
    assert_eq!(
        std::fs::read_to_string(&final_path).expect("real Chromium /dl file"),
        "hello-world",
        "BP-8 E2E: real Chromium /dl contents mismatch"
    );
    assert_eq!(
        bp.read_with(&vcx, |b, _| b.tab_title()).as_deref(),
        Some("Page A"),
        "KK8: download navigation must keep committed page title instead of ERR_ABORTED"
    );
    vcx.simulate_keystrokes("alt-left");
    wait_title(&mut vcx, &bp, "Prev Page");

    bp.update_in(&mut vcx, |bp, window, cx| {
        bp.load_url(format!("http://127.0.0.1:{port}/dl.exe"), window, cx);
    });
    let deadline2 = Instant::now() + Duration::from_secs(15);
    let mut exe_id = None;
    while Instant::now() < deadline2 {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        if let Some(row) = browser_downloads_snapshot().into_iter().find(|r| {
            r.file_name == "evil.exe" && r.state == DownloadRowState::AwaitingDangerousDecision
        }) {
            exe_id = Some(row.id);
            break;
        }
        thread::sleep(Duration::from_millis(80));
    }
    let exe_id = exe_id.expect("BP-8 E2E: real Chromium /dl.exe must hold in staging");
    assert!(!dest_dir.join("evil.exe").exists());
    assert!(discard_dangerous_download(exe_id));
    // KK2 regression: clearing the last finished row unmounts the toolbar button even though the
    // completed /dl was never seen in the popover.
    let _ = clear_finished_downloads();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("browser-downloads-trigger").is_none(),
        "KK2: an unseen marker with no rows left must not pin the downloads button ({:?})",
        browser_downloads_snapshot()
    );

    drop(bp);
    drop(vcx);
    stop.store(true, Ordering::Relaxed);
    let _ = srv.join();
    let _ = std::fs::remove_dir_all(&base);
}

#[gpui::test]
fn bp9_bp10_comment_console_and_settings_audit_contracts(cx: &mut gpui::TestAppContext) {
    let _serial = serial_browser_globals();
    use gpui::{AppContext as _, VisualTestContext};
    use gpui_component::Root;
    use sage_browser::admit_screenshot;
    use sage_core::limits::BROWSER_LIMITS;
    use sage_gpui::browser::{
        BrowserChord, BrowserPane, ConsoleDrawerState, ConsoleFilter,
        build_chromium_launch_args_for_mode, reserved_browser_chord, sanitize_history_url,
    };
    use sage_gpui::runtime::BackendRuntime;
    use sage_gpui::state::WorkbenchState;
    use sage_workbench_store::SearchEngine;

    cx.update(gpui_component::init);
    cx.update(sage_gpui::shell::register_keybindings);

    // 1. Screenshot admission bounds.
    assert!(admit_screenshot(240, 36, 1024).is_ok());
    assert!(admit_screenshot(240, 36, BROWSER_LIMITS.screenshot_bytes + 1).is_err());

    // 2. P2-2 / P3-8 / P3-9: ConsoleDrawerState handles multibyte >2048 B & 5 MB strings without
    // panic, bounds exact UTF-8 byte lengths, redacts tokens, and suspends when closed.
    let mut console = ConsoleDrawerState::default();
    assert!(console.is_suspended());
    console.push_event("log", "ignored-while-closed");
    assert!(console.entries().is_empty());
    console.set_open(true);
    assert!(!console.is_suspended());
    let cap = BROWSER_LIMITS.diagnostic_text_bytes;
    for (case_label, arg_text, prefix) in [
        ("multibyte-over-cap", "é".repeat(2000), "é"),
        ("five-mb-ascii", "A".repeat(5 * 1024 * 1024), "A"),
    ] {
        console.push_event("log", &arg_text);
        let last = console.entries().back().expect("entry present");
        assert_eq!(
            last.1.len(),
            cap,
            "P2-2 ({case_label}): must bound to exact {cap} B on char boundary"
        );
        assert!(
            last.1.starts_with(prefix),
            "P3-9 ({case_label}): incremental cache must append newest entry"
        );
    }
    console.push_event("error", "Authorization: Bearer abcdef1234567890");
    console.set_filter(ConsoleFilter::Errors);
    assert_eq!(console.entries().len(), 1);
    assert!(!console.entries()[0].1.contains("abcdef1234567890"));
    console.clear();
    assert!(console.entries().is_empty());
    console.set_open(false);
    assert!(console.is_suspended());

    // PP1 + W52-P3-3 + S2/KK16: launch args omit --user-agent= (which empties navigator.userAgentData
    // brands in Chromium), never expose HeadlessChrome, and preserve encoded queries.
    let launch_args =
        build_chromium_launch_args_for_mode(std::path::Path::new("C:\\tmp\\p"), 1024, 720, None);
    assert!(
        launch_args
            .iter()
            .any(|a| a == "--disable-blink-features=AutomationControlled")
    );
    assert!(
        launch_args
            .iter()
            .all(|a| !a.starts_with("--user-agent=") && !a.contains("HeadlessChrome")),
        "PP1: launch args must omit --user-agent= so chrome://version exposes full Sec-CH-UA brands"
    );
    assert_eq!(
        sanitize_history_url("https://httpbin.org/anything?q=a%3B%20b&token=secret").as_deref(),
        Some("https://httpbin.org/anything?q=a%3B%20b"),
        "S2/KK16: preserve %3B%20 verbatim while stripping sensitive token"
    );

    // 3. BP-9 UI + chords: toolbar toggle & F12 / Ctrl+Shift+. work on mounted BrowserPane.
    let chord_ev = |key: &str, shift: bool| gpui::KeyDownEvent {
        keystroke: gpui::Keystroke {
            modifiers: gpui::Modifiers {
                control: !cfg!(target_os = "macos"),
                platform: cfg!(target_os = "macos"),
                shift,
                ..Default::default()
            },
            key: key.to_owned(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    };
    assert_eq!(
        reserved_browser_chord(&chord_ev(".", true)),
        Some(BrowserChord::ToggleCommentMode)
    );
    assert_eq!(
        reserved_browser_chord(&chord_ev("j", true)),
        Some(BrowserChord::ToggleConsole)
    );

    let dir = std::env::temp_dir().join(format!("sage-bp9-10-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let rt = BackendRuntime::open_in(dir.clone()).unwrap();
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let mut bp_slot: Option<gpui::Entity<BrowserPane>> = None;
    let bp_win = cx.add_window(|window, cx| {
        let bp = cx.new(|cx| BrowserPane::new_for_tab(state.clone(), 1, window, cx));
        bp_slot = Some(bp.clone());
        Root::new(bp, window, cx)
    });
    let mut bp_vcx = VisualTestContext::from_window(bp_win.into(), cx);
    bp_vcx.update(|w, cx| w.draw(cx).clear(cx));
    let bp = bp_slot.unwrap();
    let comment_btn = bp_vcx
        .debug_bounds("browser-comment-toggle")
        .expect("BP-9: toolbar comment button")
        .center();
    bp_vcx.simulate_click(comment_btn, gpui::Modifiers::none());
    bp_vcx.run_until_parked();
    assert!(bp.read_with(&bp_vcx, |b, _| b.is_comment_mode_active()));
    bp_vcx.simulate_keystrokes("f12");
    bp_vcx.run_until_parked();
    bp_vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        bp.read_with(&bp_vcx, |b, _| b.is_console_open())
            && bp_vcx.debug_bounds("browser-console-drawer").is_some(),
        "BP-9: F12 must open browser-console-drawer"
    );
    bp_vcx.simulate_keystrokes("f12");
    bp_vcx.run_until_parked();
    bp_vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(bp_vcx.debug_bounds("browser-console-drawer").is_none());
    // T1/T9 + T6: no always-on autofill eye-off icon and no Pinned Apps bar under toolbar.
    assert!(
        bp_vcx.debug_bounds("browser-autofill-trigger").is_none(),
        "T1/T9: autofill button must hide when no saved login exists"
    );
    assert!(
        bp_vcx.debug_bounds("browser-toggle-pin-form").is_none(),
        "T6: Pinned Apps bar must be deleted"
    );
    // W49-P2-7 / P3-9: chip thumbnails decode asynchronously at <= 48x48 icon size (never 2048px
    // full textures on UI thread), over-cap emits toast, and purge/clear frees cached thumbnails.
    let big_bgra = vec![200u8; 96 * 96 * 4];
    let big_png = sage_gpui::mermaid::encode_bgra_png(96, 96, &big_bgra).unwrap();
    state.update(&mut bp_vcx, |s, cx| {
        let img_png = || {
            (
                sage_acp_protocol::intent::ImageMediaType::Png,
                big_png.clone(),
            )
        };
        assert!(s.push_rich_context_chip(
            "__draft__",
            "6 annotations".into(),
            "p1".into(),
            vec!["1. A".into()],
            (0..6).map(|_| img_png()).collect(),
            cx,
        ));
        assert!(s.push_rich_context_chip(
            "__draft__",
            "5 annotations".into(),
            "p2".into(),
            vec!["1. B".into()],
            (0..5).map(|_| img_png()).collect(),
            cx,
        ));
        let chips = s.context_chips_for("__draft__");
        let total_imgs: usize = chips.iter().map(|c| c.images.len()).sum();
        assert_eq!(total_imgs, sage_gpui::state::MAX_ATTACHMENTS);
        assert!(
            s.toasts
                .iter()
                .any(|t| t.message.contains("Some screenshots were omitted")),
            "P3-9: truncating chip screenshots over cap must notify user"
        );
    });
    bp_vcx.run_until_parked();
    state.read_with(&bp_vcx, |s, _| {
        let thumb = s
            .context_chips_for("__draft__")
            .first()
            .and_then(|c| c.thumbnails.first())
            .expect("W49-P2-7: async 48px thumbnail decoded");
        let sz = thumb.size(0);
        assert_eq!((u32::from(sz.width), u32::from(sz.height)), (48, 48));
    });
    state.update(&mut bp_vcx, |s, cx| {
        s.purge_chat_ephemeral_state("__draft__", cx);
    });
    // P2-2: shared autofill source check matches local logins by exact origin AND external-vault
    // provider on PATH without spawning the external CLI.
    assert!(!rt.has_autofill_source_for_origin("https://login.example"));
    let csv_path = dir.join("logins.csv");
    std::fs::write(
        &csv_path,
        "url,username,password\nhttps://login.example/signin,alice,pw-test\n",
    )
    .unwrap();
    let _ = rt.passwords().begin_import().unwrap().import(csv_path);
    assert!(rt.has_autofill_source_for_origin("https://login.example"));
    assert!(!rt.has_autofill_source_for_origin("https://other.example"));
    // (External-vault PATH probe lives in isolated binary `tests/autofill_vault_path_contract.rs`.)
    // MM3 + T4/KK11 + A2/A3: navigation exits comment mode, loading starts on load_url and clears
    // on Stop ×, and clicking host pill expands full URL immediately without losing keystrokes.
    assert!(bp.read_with(&bp_vcx, |b, _| b.is_comment_mode_active()));
    bp.update_in(&mut bp_vcx, |b, w, cx| {
        b.load_url("https://en.wikipedia.org/wiki/Rust".to_owned(), w, cx);
    });
    bp_vcx.run_until_parked();
    assert!(
        !bp.read_with(&bp_vcx, |b, _| b.is_comment_mode_active()),
        "MM3: navigating must exit comment mode"
    );
    bp_vcx.update(|w, cx| w.draw(cx).clear(cx));
    let stop_pt = bp_vcx
        .debug_bounds("browser-stop")
        .expect("T4/KK11: load_url must show stop × while loading");
    bp_vcx.simulate_click(stop_pt.center(), gpui::Modifiers::none());
    bp_vcx.run_until_parked();
    bp_vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        bp_vcx.debug_bounds("browser-reload").is_some(),
        "T4/KK11: clicking stop × must clear loading flag back to reload"
    );
    let host_pill = bp_vcx
        .debug_bounds("browser-url-host-pill")
        .expect("A2: unfocused address bar must show centered host pill");
    bp_vcx.simulate_click(host_pill.center(), gpui::Modifiers::none());
    bp_vcx.run_until_parked();
    bp_vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        bp_vcx.debug_bounds("browser-url-host-pill").is_none(),
        "A2: clicking host pill must immediately swap into focused full-URL input"
    );
    bp_vcx.simulate_input("file:///C:/typed-immediately");
    bp_vcx.simulate_keystrokes("enter");
    bp_vcx.run_until_parked();
    bp_vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        state.read_with(&bp_vcx, |s, _| {
            s.toasts.iter().any(|t| t.message.contains("Local files"))
        }),
        "A3/KK21: typing immediately after clicking host pill + Enter must never drop keystrokes"
    );
    // M2/KK19: ⋯ -> Downloads opens list repeatedly even after opening Settings.
    for _ in 0..2 {
        let menu_pt = bp_vcx
            .debug_bounds("browser-menu-trigger")
            .expect("menu trigger")
            .center();
        bp_vcx.simulate_click(menu_pt, gpui::Modifiers::none());
        bp_vcx.run_until_parked();
        bp_vcx.update(|w, cx| w.draw(cx).clear(cx));
        let dl_item = bp_vcx
            .debug_bounds("browser-menu-downloads")
            .expect("menu downloads row")
            .center();
        bp_vcx.simulate_click(dl_item, gpui::Modifiers::none());
        bp_vcx.run_until_parked();
        bp_vcx.update(|w, cx| w.draw(cx).clear(cx));
        assert!(
            bp_vcx.debug_bounds("browser-downloads-popover").is_some(),
            "M2/KK19: menu -> Downloads must always open browser-downloads-popover"
        );
        let set_btn = bp_vcx
            .debug_bounds("browser-dl-settings")
            .expect("downloads settings btn")
            .center();
        bp_vcx.simulate_click(set_btn, gpui::Modifiers::none());
        bp_vcx.run_until_parked();
        bp_vcx.update(|w, cx| w.draw(cx).clear(cx));
    }

    // 4. BP-10 + S1/KK15: Settings > Browser hides Developer Mode AND Browser Runtime jargon box.
    state.update(&mut bp_vcx, |s, cx| {
        s.open_browser_settings(sage_gpui::state::BrowserSettingsTarget::General, cx);
    });
    let s_win = cx.add_window(|window, cx| {
        let sv = cx.new(|cx| sage_gpui::settings::SettingsView::new(state.clone(), window, cx));
        Root::new(sv, window, cx)
    });
    let mut s_vcx = VisualTestContext::from_window(s_win.into(), cx);
    s_vcx.run_until_parked();
    s_vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        s_vcx.debug_bounds("browser-dev-mode").is_none()
            && s_vcx.debug_bounds("browser-manage-passwords").is_none(),
        "BP-10 & S1/KK15: Developer Mode switch and Browser Runtime card must be deleted"
    );
    for sel in [
        "browser-show-full-url",
        "browser-engine-duckduckgo",
        "browser-ask-download",
        "browser-open-clear-data",
    ] {
        let pt = s_vcx
            .debug_bounds(sel)
            .unwrap_or_else(|| panic!("BP-10: missing Settings > Browser control {sel}"))
            .center();
        s_vcx.simulate_click(pt, gpui::Modifiers::none());
        s_vcx.run_until_parked();
        s_vcx.update(|w, cx| w.draw(cx).clear(cx));
    }
    let prefs = rt.settings().browser_preferences().unwrap();
    assert!(prefs.show_full_url);
    assert_eq!(prefs.search_engine, SearchEngine::DuckDuckGo);
    assert!(prefs.ask_download);
    assert!(
        s_vcx.debug_bounds("browser-clear-range-all-time").is_some(),
        "BP-10: Clear browsing data panel must open on click"
    );

    stop_inflight_navigation(&mut bp_vcx);
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn w49_p2_7_worker_and_page_share_identical_client_identity(cx: &mut gpui::TestAppContext) {
    let _serial = serial_browser_globals();
    use gpui::{AppContext as _, VisualTestContext};
    use gpui_component::Root;
    use sage_gpui::browser::BrowserPane;
    use sage_gpui::runtime::BackendRuntime;
    use sage_gpui::state::WorkbenchState;
    use std::collections::HashMap;
    use std::io::{Read as _, Write as _};
    use std::sync::{Arc, Mutex};

    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let captured: Arc<Mutex<HashMap<String, HashMap<String, String>>>> = Default::default();
    let cap_srv = Arc::clone(&captured);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind test server");
    let addr = listener.local_addr().unwrap();
    let _srv = std::thread::spawn(move || {
        // Chrome preconnects sockets it may never use; one thread per connection keeps an idle
        // preconnect from blocking every later request behind its `read`.
        for stream in listener.incoming().flatten().take(64) {
            let cap_srv = Arc::clone(&cap_srv);
            std::thread::spawn(move || {
                let mut s = stream;
                let mut buf = [0u8; 4096];
                let Ok(n) = s.read(&mut buf) else { return };
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                let mut hdrs = HashMap::new();
                for line in req.lines().skip(1) {
                    if let Some((k, v)) = line.split_once(':') {
                        hdrs.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
                    }
                }
                let route = path.split('?').next().unwrap_or(path);
                if matches!(
                    route,
                    "/page-hdrs"
                        | "/worker-hdrs"
                        | "/nested-worker-hdrs"
                        | "/popup-hdrs"
                        | "/worker.js"
                        | "/nested-worker.js"
                ) {
                    if matches!(route, "/worker-hdrs" | "/nested-worker-hdrs") {
                        hdrs.insert("x-req-path".to_owned(), path.to_owned());
                    }
                    cap_srv.lock().unwrap().insert(route.to_owned(), hdrs);
                }
                let (ct, body) = match route {
                    "/worker.js" => (
                        "application/javascript",
                        "const nw=new Worker('/nested-worker.js');\
                     const br=navigator.userAgentData?navigator.userAgentData.brands.map(b=>b.brand+'/'+b.version).join(','):'';\
                     nw.onmessage=()=>fetch('/worker-hdrs?brands='+encodeURIComponent(br)).then(()=>postMessage('ok'));",
                    ),
                    "/nested-worker.js" => (
                        "application/javascript",
                        "const br=navigator.userAgentData?navigator.userAgentData.brands.map(b=>b.brand+'/'+b.version).join(','):'';\
                     fetch('/nested-worker-hdrs?ua='+encodeURIComponent(navigator.userAgent)+'&brands='+encodeURIComponent(br))\
                     .then(()=>postMessage('ok'));",
                    ),
                    "/shadow-scroll" => (
                        "text/html",
                        "<!doctype html><html><head><title>ShadowScroll</title></head><body style='margin:0;height:2000px;background:#fff'>\
                     <div style='height:650px'></div><div id='host' style='width:300px;height:120px'></div>\
                     <script>const sr=document.getElementById('host').attachShadow({mode:'closed'});\
                     sr.innerHTML='<input type=\"password\" value=\"S3CR3T\" style=\"width:280px;height:100px;background:#00ff00;border:0\">';\
                     window.scrollTo(0,600);</script></body></html>",
                    ),
                    "/wheel-stall" => (
                        "text/html",
                        "<!doctype html><html><head><title>W0</title></head>\
                     <body style='margin:0;height:2400px;background:#fff'>\
                     <script>let stalled=false;\
                     window.addEventListener('wheel',()=>{if(!stalled){stalled=true;\
                     const end=performance.now()+3600;while(performance.now()<end){}}},{passive:false});\
                     window.addEventListener('scroll',()=>{document.title='W'+Math.round(window.scrollY)});\
                     </script></body></html>",
                    ),
                    "/" => (
                        "text/html",
                        "<!doctype html><html><head><title>IDTest</title></head><body style='margin:0'>\
                     <a id='pop' target='_blank' href='/popup-hdrs' style='display:block;width:300px;height:120px;background:#eee'>open</a>\
                     <script>fetch('/page-hdrs');const w=new Worker('/worker.js');\
                     w.onmessage=()=>{document.title='ID_DONE'};</script></body></html>",
                    ),
                    _ => ("text/plain", "ok"),
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes());
            });
        }
    });

    let dir = std::env::temp_dir().join(format!("sage-w49-p27-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let rt = BackendRuntime::open_in(dir.clone()).unwrap();
    let state = cx.new(|_| WorkbenchState::new(rt));
    let mut slot = None;
    let win = cx.add_window(|w, cx| {
        let bp = cx.new(|cx| BrowserPane::new_for_tab(state.clone(), 91, w, cx));
        slot = Some(bp.clone());
        Root::new(bp, w, cx)
    });
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    let bp = slot.unwrap();
    let host_addr = format!("localhost:{}", addr.port());
    bp.update_in(&mut vcx, |b, w, cx| {
        b.load_url(format!("http://{host_addr}/"), w, cx);
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let mut clicked_popup = false;
    while std::time::Instant::now() < deadline {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        if !clicked_popup
            && let Some(fb) = vcx.debug_bounds("browser-live-frame")
            && captured.lock().unwrap().contains_key("/page-hdrs")
        {
            clicked_popup = true;
            let pt = gpui::point(fb.origin.x + gpui::px(80.0), fb.origin.y + gpui::px(40.0));
            vcx.simulate_mouse_down(pt, gpui::MouseButton::Left, gpui::Modifiers::none());
            vcx.simulate_mouse_up(pt, gpui::MouseButton::Left, gpui::Modifiers::none());
        }
        let g = captured.lock().unwrap();
        if g.contains_key("/page-hdrs")
            && g.contains_key("/worker-hdrs")
            && g.contains_key("/nested-worker-hdrs")
            && g.contains_key("/popup-hdrs")
        {
            break;
        }
        drop(g);
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
    let g = captured.lock().unwrap();
    let page = g
        .get("/page-hdrs")
        .expect("P2-7: page fetch reached server");
    let worker = g
        .get("/worker-hdrs")
        .expect("P2-7: dedicated worker fetch reached server");
    let nested = g
        .get("/nested-worker-hdrs")
        .expect("W53-P3-5: nested dedicated worker fetch reached server");
    let worker_path = worker
        .get("x-req-path")
        .expect("PP1: worker query path recorded");
    let nested_path = nested
        .get("x-req-path")
        .expect("W53-P3-5: nested worker query path recorded");
    assert!(
        !nested_path.contains("HeadlessChrome") && !worker_path.contains("HeadlessChrome"),
        "W53-P3-5: worker/nested JS identity leaked HeadlessChrome: worker={worker_path} nested={nested_path}"
    );
    assert!(
        worker_path.contains("Chromium") && nested_path.contains("Chromium"),
        "PP1: worker/nested navigator.userAgentData.brands must carry real Chromium brands: worker={worker_path} nested={nested_path}"
    );
    let popup = g
        .get("/popup-hdrs")
        .expect("W50-P2-3: user-activated popup link fetch reached server");
    println!(
        "w49_p2_7 captured headers:\n  page={page:?}\n  worker.js={:?}\n  nested-worker.js={:?}\n  worker={worker:?}\n  nested={nested:?}\n  popup={popup:?}",
        g.get("/worker.js"),
        g.get("/nested-worker.js"),
    );
    let p_ua = page.get("user-agent").expect("page user-agent");
    assert!(!p_ua.contains("HeadlessChrome/"));
    assert_eq!(
        worker.get("user-agent"),
        Some(p_ua),
        "PP1: worker user-agent must match page"
    );
    assert_eq!(
        nested.get("user-agent"),
        Some(p_ua),
        "W53-P3-5: nested worker user-agent must match page"
    );
    for hdr in [
        "user-agent",
        "sec-ch-ua",
        "sec-ch-ua-mobile",
        "sec-ch-ua-platform",
    ] {
        let pv = page
            .get(hdr)
            .unwrap_or_else(|| panic!("PP1: page missing {hdr}"));
        let popv = popup
            .get(hdr)
            .unwrap_or_else(|| panic!("PP1: popup missing {hdr}"));
        assert_eq!(popv, pv, "PP1: popup {hdr} must match page");
        assert!(
            !pv.contains("HeadlessChrome"),
            "PP1: {hdr} must never expose HeadlessChrome: {pv}"
        );
    }
    assert_worker_hints_never_contradict_page(page, worker, nested);
    let desktop_ua = p_ua.clone();
    drop(g);
    // Scope Cut 1 / P2-5: scrolled page with a closed-shadow-root password field must attach a
    // PNG whose password pixels are solid-masked (#18181b), never leaking raw #00ff00 pixels.
    bp.update_in(&mut vcx, |b, w, cx| {
        b.load_url(format!("http://{addr}/shadow-scroll"), w, cx);
    });
    let shadow_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < shadow_deadline {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        if vcx.debug_bounds("browser-live-frame").is_some()
            && bp.read_with(&vcx, |b, _| {
                b.tab_title().as_deref() == Some("ShadowScroll")
            })
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
    let comment_pt = vcx
        .debug_bounds("browser-comment-toggle")
        .expect("comment toggle")
        .center();
    vcx.simulate_click(comment_pt, gpui::Modifiers::none());
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let surface = vcx
        .debug_bounds("browser-live-frame")
        .expect("browser-live-frame must be mounted for shadow-scroll capture");
    let p0 = gpui::point(
        surface.origin.x + gpui::px(10.0),
        surface.origin.y + gpui::px(40.0),
    );
    let p1 = gpui::point(
        surface.origin.x + gpui::px(290.0),
        surface.origin.y + gpui::px(170.0),
    );
    vcx.simulate_mouse_down(p0, gpui::MouseButton::Left, gpui::Modifiers::none());
    vcx.simulate_mouse_move(p1, gpui::MouseButton::Left, gpui::Modifiers::none());
    vcx.simulate_mouse_up(p1, gpui::MouseButton::Left, gpui::Modifiers::none());
    let pick_deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while std::time::Instant::now() < pick_deadline {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        if vcx.debug_bounds("browser-annotation-mark-1").is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
    assert!(
        vcx.debug_bounds("browser-annotation-mark-1").is_some(),
        "Scope Cut 1: area drag must create mark 1"
    );
    let send_b = vcx
        .debug_bounds("browser-annotation-send")
        .expect("annotation send button");
    vcx.simulate_click(send_b.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    let svg = vcx.update(|_, cx| cx.svg_renderer());
    state.read_with(&vcx, |s, _| {
        let chips = s.context_chips_for("__draft__");
        assert_eq!(chips.len(), 1, "P2-5: Send must attach 1 annotation chip");
        let chip = &chips[0];
        assert!(
            !chip.payload.contains("S3CR3T"),
            "P2-5: closed-shadow password value must never leak into chip payload"
        );
        assert_eq!(
            chip.images.len(),
            1,
            "NN1/Scope Cut 1: masked capture must attach PNG image (not withhold)"
        );
        let decoded = gpui::Image::from_bytes(gpui::ImageFormat::Png, chip.images[0].1.clone())
            .to_image_data(svg)
            .expect("decode masked PNG");
        let bgra = decoded.as_bytes(0).expect("masked PNG pixels");
        let green_px = bgra
            .chunks_exact(4)
            .filter(|px| px[0] < 30 && px[1] > 220 && px[2] < 30)
            .count();
        let masked_px = bgra
            .chunks_exact(4)
            .filter(|px| *px == sage_browser::MASK_FILL_BGRA)
            .count();
        assert_eq!(
            green_px, 0,
            "P2-5: closed-shadow #00ff00 pixels must be masked"
        );
        assert!(
            masked_px > 0,
            "P2-5: masked PNG must contain #18181b mask pixels"
        );
    });
    // PP2 / W52-P2-2: one timed-out wheel round-trip (3.6s JS stall > 3s INPUT_TIMEOUT) must
    // recover cleanly so wheel #2 advances scrollY PAST wheel #1's settled y1 AND repaints a new
    // LiveFrame (distinct Arc pointer).
    bp.update_in(&mut vcx, |b, w, cx| {
        b.load_url(format!("http://{addr}/wheel-stall"), w, cx);
    });
    let read_wy = |vcx: &VisualTestContext| -> Option<i32> {
        bp.read_with(vcx, |b, _| {
            b.tab_title()
                .and_then(|t| t.strip_prefix('W').and_then(|n| n.parse::<i32>().ok()))
        })
    };
    let ws_dl = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < ws_dl {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        if vcx.debug_bounds("browser-live-frame").is_some() && read_wy(&vcx) == Some(0) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(60));
    }
    let fb = vcx
        .debug_bounds("browser-live-frame")
        .expect("wheel-stall frame");
    let send_wheel = |vcx: &mut VisualTestContext| {
        vcx.simulate_event(gpui::ScrollEvent {
            position: fb.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-160.0))),
            modifiers: gpui::Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            ..Default::default()
        });
    };
    send_wheel(&mut vcx);
    std::thread::sleep(std::time::Duration::from_millis(4200));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let y1 = read_wy(&vcx).unwrap_or(0);
    let ptr_before_w2 = bp
        .read_with(&vcx, |b, _| {
            b.preview_thumbnail()
                .map(|img| std::sync::Arc::as_ptr(&img) as usize)
        })
        .unwrap_or(0);
    // W53-P2-1 / W54 wheel burst: 5 ticks in rapid succession must advance scrollY and deliver
    // a new screencast frame quickly without blocking 180 ms serially per tick.
    let burst_t0 = std::time::Instant::now();
    for _ in 0..5 {
        send_wheel(&mut vcx);
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    }
    let (mut y2, mut repainted) = (y1, false);
    let sc_dl = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while std::time::Instant::now() < sc_dl {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        if let Some(y) = read_wy(&vcx) {
            y2 = y;
        }
        if bp.read_with(&vcx, |b, _| {
            b.preview_thumbnail()
                .map(|img| std::sync::Arc::as_ptr(&img) as usize)
        }) != Some(ptr_before_w2)
        {
            repainted = true;
        }
        if y2 > y1 + 40 && repainted {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    assert!(
        y2 > y1 + 40 && repainted && burst_t0.elapsed() < std::time::Duration::from_secs(3),
        "PP2: 5-tick burst after timeout must advance (y1={y1}, y2={y2}) AND repaint quickly (repainted={repainted}, elapsed={:?})",
        burst_t0.elapsed()
    );

    // W57-P2-1: switching the tab to Mobile flips dedicated and nested worker identity with the
    // page (workers inherit the page override; Sage no longer pins desktop identity on them).
    for sel in [
        "browser-menu-trigger",
        "browser-menu-device",
        "browser-vp-mobile",
    ] {
        let b = vcx
            .debug_bounds(sel)
            .unwrap_or_else(|| panic!("W57-P2-1: {sel} bounds"));
        vcx.simulate_click(b.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    }
    let frame_px_w = |vcx: &VisualTestContext| {
        bp.read_with(vcx, |b, _| {
            b.preview_thumbnail()
                .map(|img| u32::from(img.size(0).width))
        })
    };
    let vp_dl = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while std::time::Instant::now() < vp_dl && frame_px_w(&vcx).is_none_or(|w| w > 4 * 390) {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        frame_px_w(&vcx).is_some_and(|w| w <= 4 * 390),
        "W57-P2-1 setup: Mobile 390 CSS px viewport must be applied (frame px w={:?})",
        frame_px_w(&vcx)
    );
    captured.lock().unwrap().clear();
    bp.update_in(&mut vcx, |b, w, cx| {
        b.load_url(format!("http://{host_addr}/"), w, cx);
    });
    let mobile_dl = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while std::time::Instant::now() < mobile_dl {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        let g = captured.lock().unwrap();
        if ["/page-hdrs", "/worker-hdrs", "/nested-worker-hdrs"]
            .iter()
            .all(|k| g.contains_key(*k))
        {
            break;
        }
        drop(g);
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
    let g = captured.lock().unwrap();
    let (m_page, m_worker, m_nested) = (
        g.get("/page-hdrs").expect("W57-P2-1: mobile page fetch"),
        g.get("/worker-hdrs")
            .expect("W57-P2-1: mobile worker fetch"),
        g.get("/nested-worker-hdrs")
            .expect("W57-P2-1: mobile nested worker fetch"),
    );
    let m_ua = m_page.get("user-agent").expect("mobile page user-agent");
    assert!(
        m_ua.contains("Android") && m_ua.contains("Mobile Safari/") && *m_ua != desktop_ua,
        "W57-P2-1: Mobile mode must flip the page UA (got {m_ua})"
    );
    assert_eq!(
        m_page.get("sec-ch-ua-mobile").map(String::as_str),
        Some("?1")
    );
    assert_eq!(
        (m_worker.get("user-agent"), m_nested.get("user-agent")),
        (Some(m_ua), Some(m_ua)),
        "W57-P2-1: Mobile mode must flip dedicated and nested worker UA with the page"
    );
    assert_worker_hints_never_contradict_page(m_page, m_worker, m_nested);
    drop(g);
    let _ = std::fs::remove_dir_all(&dir);
}

/// W57-P2-1: worker client-hint headers are never hand-injected. Stock Chrome sends none from
/// dedicated workers; any that Chromium does send must match the owning page.
fn assert_worker_hints_never_contradict_page(
    page: &std::collections::HashMap<String, String>,
    worker: &std::collections::HashMap<String, String>,
    nested: &std::collections::HashMap<String, String>,
) {
    for hdr in ["sec-ch-ua", "sec-ch-ua-mobile", "sec-ch-ua-platform"] {
        for (who, hdrs) in [("worker", worker), ("nested worker", nested)] {
            assert!(
                hdrs.get(hdr).is_none_or(|v| Some(v) == page.get(hdr)),
                "W57-P2-1: {who} {hdr} {:?} contradicts page {:?}",
                hdrs.get(hdr),
                page.get(hdr)
            );
        }
    }
}
