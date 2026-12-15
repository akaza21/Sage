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
    MAX_OMNIBOX_SUGGESTIONS, OmniboxDecision, UrlSecurityKind, build_chromium_launch_args_for_mode,
    classify_window_open_event, format_display_url, is_sandbox_request_allowed,
    load_recent_origins, looks_like_url, orphan_popup_target_to_close, prepare_browser_profile,
    query_history_suggestions, reserved_browser_chord, resolve_omnibox_input,
    sandbox_fetch_command, search_url, shared_host_is_alive, url_security_kind,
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
    assert!(
        evicted
            .iter()
            .any(|a| matches!(a, LifecycleAction::Unload(_))),
        "memory cap must evict frozen tab"
    );
    assert!(lc.transition_count() >= 10);

    // 2. Persistent profile lock: first holder locks sibling dir; second falls back to ephemeral.
    let prof_dir = std::env::temp_dir().join(format!("sage-bprof-{}", uuid::Uuid::new_v4()));
    let (p1, warn1) = prepare_browser_profile(&prof_dir).expect("first profile lock");
    assert!(!p1.ephemeral && !warn1 && p1.dir == prof_dir);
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

    // 3. Launch args: standard shared host has Audio ON + limit 12; artifact sandbox mutes + limit 2.
    let std_args = build_chromium_launch_args_for_mode(Path::new("p"), 1024, 720, None);
    assert!(!std_args.iter().any(|a| a == "--mute-audio"));
    assert!(std_args.iter().any(|a| a == "--renderer-process-limit=12"));
    let sb_args = build_chromium_launch_args_for_mode(
        Path::new("p"),
        1024,
        720,
        Some("http://127.0.0.1:4321/preview"),
    );
    assert!(sb_args.iter().any(|a| a == "--mute-audio"));
    assert!(sb_args.iter().any(|a| a == "--renderer-process-limit=2"));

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
    assert_eq!(
        orphan_popup_target_to_close(&json!({
            "method": "Target.targetCreated",
            "params": { "targetInfo": { "type": "page", "targetId": "POP1", "openerId": "MAIN" } }
        }))
        .as_deref(),
        Some("POP1")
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
    assert_eq!(runtime.browser_profile_dir(), base.join("browser-profile"));
    let proj_a = runtime.create_project(&repo_a).unwrap().project.unwrap();
    let proj_b = runtime.create_project(&repo_b).unwrap().project.unwrap();

    // 1. Per-project tab isolation + chat-link URL dedupe + restart restores Unloaded (0 MB Chromium).
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    let (tab_a1, tab_a_dup) = state.update(cx, |s, cx| {
        s.active_project = Some(proj_a.clone());
        let t1 = s
            .open_or_focus_browser_url("https://example.com".into(), cx)
            .unwrap();
        let t_dup = s
            .open_or_focus_browser_url("https://example.com/".into(), cx)
            .unwrap();
        (t1, t_dup)
    });
    assert_eq!(
        tab_a1, tab_a_dup,
        "chat link must focus existing normalized URL"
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
    });

    // Simulate app restart: restored tabs load as Unloaded with no Chromium launched.
    let saved_prefs = runtime
        .settings()
        .set_browser_preferences(BrowserPreferences {
            show_full_url: true,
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

    let restarted = cx.new(|_| WorkbenchState::new(runtime));
    restarted.read_with(cx, |s, _| {
        assert_eq!(s.browser_tabs.len(), 2);
        assert!(
            s.browser_tabs
                .iter()
                .all(|t| t.lifecycle_state == BrowserTabState::Unloaded)
        );
    });
    assert!(!shared_host_is_alive(), "startup must keep 0 MB Chromium");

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

    let bar_center = vcx
        .debug_bounds("browser-url-bar")
        .expect("browser-url-bar bounds")
        .center();
    vcx.simulate_click(bar_center, Modifiers::none());
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.simulate_input("example.org");
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    // Verify via pressing Enter -> load_url normalizes to https://example.org/ (NOT appended!).
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let final_url = pane_ent.read_with(&vcx, |bp, _| bp.current_url().map(str::to_owned));
    assert_eq!(
        final_url.as_deref(),
        Some("https://example.org/"),
        "L1: first click into address bar must select all so typing replaces URL, not appends"
    );

    let _ = std::fs::remove_dir_all(&base);
}
