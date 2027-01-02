mod browser_pane;

use std::collections::{HashMap, HashSet};
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use browser_pane::*;
use gpui::{
    AppContext as _, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px,
};
use gpui_component::Root;
use sage_core::limits::BROWSER_LIMITS;
use sage_gpui_core::browser::{
    AwakeReason, BrowserLifecyclePolicy, BrowserPane, BrowserTabLifecycle, BrowserTabState,
    ClearBrowsingDataRequest, ClearTimeRange, ConsoleDrawerState, DownloadRowState,
    LifecycleAction, MAX_URL_BYTES, OmniboxDecision, PopupTargetAction, browser_downloads_snapshot,
    build_chromium_launch_args_for_mode, cache_favicon_png, classify_popup_target,
    cleanup_legacy_sibling_browser_profile_checked, clear_browsing_data, clear_finished_downloads,
    clear_site_data_for_origin, decode_admitted_favicon_data_url, discard_dangerous_download,
    extract_top_level_cdp_id, prepare_browser_profile, resolve_omnibox_input, sanitize_history_url,
    sanitize_url_for_persistence, sanitize_url_for_prompt, shared_host_is_alive,
    sync_download_preferences,
};
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{
    BrowserSettingsTarget, MAX_ATTACHMENTS, RightPaneLens, WorkbenchState, compose_prompt,
};
use sage_gpui_core::theme::DarkThemePreset;
use sage_gpui_shell::settings::SettingsView;
use sage_gpui_shell::shell::register_keybindings;
use sage_test_support::TestTempDir;
use sage_workbench_store::{BrowserPreferences, SearchEngine, UiTheme};
use serde_json::json;

const PRIMARY: &str = if cfg!(target_os = "macos") {
    "cmd"
} else {
    "ctrl"
};

#[test]
fn a_page_request_that_arrives_in_parts_is_answered_whole() {
    let page = html(&"x".repeat(200_000));
    let whole = page.clone();
    let port = serve(move |_, request| {
        assert!(request.ends_with("\r\n\r\n"), "{request:?}");
        page.clone()
    });
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.write_all(b"GET / HTTP/1.1\r\nHost: ").unwrap();
    std::thread::sleep(Duration::from_millis(50));
    stream.write_all(b"127.0.0.1\r\n\r\n").unwrap();
    let mut answered = String::new();
    stream.read_to_string(&mut answered).unwrap();
    assert!(answered == whole);
}

#[test]
fn hidden_tabs_freeze_and_a_crashed_tab_does_not_restart_in_a_loop() {
    let policy = BrowserLifecyclePolicy::default();
    let mut tabs = BrowserTabLifecycle::new(policy);
    let mut now = Instant::now();
    let wake = |id| LifecycleAction::Wake {
        id,
        from_frozen: false,
    };
    for id in 1..=11 {
        tabs.register(id, BrowserTabState::Unloaded);
        assert_eq!(tabs.on_hover_rest(id), None, "hover starts no browser");
    }
    assert_eq!(tabs.set_visible_tab(Some(1), now), [wake(1)]);
    tabs.mark_awake(1, now);
    tabs.set_audio_state(1, true, false, now);
    tabs.set_visible_tab(Some(2), now);
    tabs.mark_awake(2, now);
    assert_eq!(tabs.awake_reasons(1), [AwakeReason::PlayingAudio]);
    now += Duration::from_secs(5);
    assert!(tabs.tick(now, 0).is_empty(), "a tab with sound stays awake");
    tabs.set_audio_state(1, true, true, now);
    now += Duration::from_secs(2);
    assert_eq!(tabs.tick(now, 0), [LifecycleAction::Freeze(1)]);
    assert_eq!(tabs.on_hover_rest(1), Some(LifecycleAction::PreThaw(1)));
    assert_eq!(tabs.on_hover_leave(1), Some(LifecycleAction::Freeze(1)));

    tabs.mark_unloaded(2);
    assert!(tabs.set_visible_tab(Some(2), now).is_empty(), "crash loop");
    tabs.set_visible_tab(None, now);
    assert_eq!(tabs.set_visible_tab(Some(2), now), [wake(2)]);
    tabs.mark_awake(2, now);

    for id in 3..=11 {
        tabs.set_visible_tab(Some(id), now);
        tabs.mark_awake(id, now);
        now += Duration::from_secs(3);
        tabs.tick(now, 0);
    }
    assert!(tabs.frozen_count() <= policy.max_frozen_tabs);
    let evicted = tabs.tick(now, policy.max_memory_bytes + 1);
    assert!(
        matches!(evicted[..], [LifecycleAction::Unload(_)]),
        "{evicted:?}"
    );
    assert!(tabs.tick(now, 0).is_empty(), "one reading ends one tab");
}

#[test]
fn a_profile_in_use_is_replaced_by_a_temporary_one_and_stores_no_passwords() {
    let folder = TestTempDir::new("sage-browser-profile");
    std::fs::write(folder.join("DevToolsActivePort"), "9222\n/devtools").unwrap();
    let (first, warned) = prepare_browser_profile(&folder).unwrap();
    assert!(!first.ephemeral && !warned && first.dir == *folder);
    assert!(!folder.join("DevToolsActivePort").exists());
    let saved = std::fs::read_to_string(folder.join("Default").join("Preferences")).unwrap();
    let saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(saved["credentials_enable_service"], false);
    assert_eq!(saved["profile"]["password_manager_enabled"], false);
    assert_eq!(saved["autofill"]["profile_enabled"], false);

    let (second, warned) = prepare_browser_profile(&folder).unwrap();
    assert!(second.ephemeral && warned);
    let temporary = second.dir.clone();
    drop(second);
    assert!(!temporary.exists());
    drop(first);
    assert!(!prepare_browser_profile(&folder).unwrap().0.ephemeral);
}

#[test]
fn only_a_marked_old_profile_beside_the_default_folder_is_removed() {
    let folder = TestTempDir::new("sage-old-browser-profile");
    let (profile, old) = (folder.join("profile"), folder.join("browser-profile"));
    std::fs::create_dir(&profile).unwrap();
    std::fs::create_dir(&old).unwrap();
    let remove = |default| cleanup_legacy_sibling_browser_profile_checked(&profile, default);
    assert!(!remove(Some(&profile)) && old.exists(), "not marked");
    std::fs::write(old.join(".sage-browser-profile.lock"), "").unwrap();
    assert!(!remove(None) && old.exists(), "not the default folder");
    assert!(remove(Some(&profile)) && !old.exists());
}

#[test]
fn chromium_opens_no_debug_port_and_the_sandbox_reaches_only_its_page() {
    let page = "http://127.0.0.1:4321/preview";
    let args =
        |page| build_chromium_launch_args_for_mode(Path::new("p"), 1024, 720, page, None, None);
    let (normal, sandbox) = (args(None), args(Some(page)));
    for (name, args) in [("normal", &normal), ("sandbox", &sandbox)] {
        let has = |flag: &str| args.iter().any(|arg| arg == flag);
        assert!(has("--remote-debugging-pipe"), "{name}");
        assert!(has("--user-data-dir=p"), "{name}");
        assert!(
            has("--disable-blink-features=AutomationControlled"),
            "{name}"
        );
        for part in [
            "--remote-debugging-port",
            "--remote-debugging-address",
            "--remote-allow-origins",
            "--user-agent=",
            "HeadlessChrome",
        ] {
            assert!(args.iter().all(|arg| !arg.contains(part)), "{name} {part}");
        }
        let disabled = args
            .iter()
            .find(|arg| arg.starts_with("--disable-features"));
        for feature in ["PasswordManager", "AutofillServerCommunication"] {
            assert!(disabled.unwrap().contains(feature), "{name} {feature}");
        }
    }
    for flag in [
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
        "--proxy-server=http://127.0.0.1:9",
        "--proxy-bypass-list=<-loopback>;127.0.0.1:4321",
        "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
    ] {
        assert!(sandbox.iter().any(|arg| arg == flag), "{flag}");
        assert!(!normal.iter().any(|arg| arg == flag), "{flag}");
    }
    let prerender = |arg: &String| arg.contains("Prerender2");
    assert!(sandbox.iter().any(prerender));
}

#[test]
fn only_a_popup_of_a_known_tab_is_adopted() {
    let known = HashSet::from(["MAIN".to_owned()]);
    let adopt = PopupTargetAction::Adopt {
        opener_id: "MAIN".into(),
        target_id: "POP".into(),
        url: "https://auth.example/".into(),
    };
    let close = PopupTargetAction::Close("POP".into());
    for (method, opener, action) in [
        ("Target.targetCreated", Some("MAIN"), adopt),
        ("Target.targetCreated", Some("UNKNOWN"), close.clone()),
        ("Target.targetInfoChanged", None, close),
    ] {
        let mut info = json!({ "type": "page", "targetId": "POP", "url": "https://auth.example/" });
        if let Some(opener) = opener {
            info["openerId"] = json!(opener);
        }
        let event = json!({ "method": method, "params": { "targetInfo": info } });
        let decided = classify_popup_target(&event, &known, false);
        assert_eq!(decided, action, "{method} {opener:?}");
    }
}

#[test]
fn the_address_bar_opens_web_pages_searches_and_refuses_local_files_and_sign_ins() {
    let google = SearchEngine::Google;
    for (typed, engine, opened) in [
        ("localhost:5173", google, "http://localhost:5173/"),
        ("example.com", google, "https://example.com/"),
        (
            "https://example.com/a%2F%2Fb?q=%E2%9C%93",
            google,
            "https://example.com/a%2F%2Fb?q=%E2%9C%93",
        ),
        (
            "rust gpui",
            google,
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
        let decided = resolve_omnibox_input(typed, None, engine);
        assert_eq!(decided, OmniboxDecision::Navigate(opened.into()), "{typed}");
    }
    for typed in [
        "file:///C:/a.html",
        "javascript:alert(1)",
        r"\\srv\share\a",
        r"C:\Windows\win.ini",
        "C:file.txt",
        r"a\b\c",
        "/etc/passwd",
        "~/.ssh/config",
        r"%APPDATA%\Sage",
        "user:pass@example.com",
        "https://user:pass@example.com/secret",
    ] {
        let decided = resolve_omnibox_input(typed, None, google);
        assert!(matches!(decided, OmniboxDecision::Refused(_)), "{typed}");
    }
}

#[test]
fn secrets_leave_an_address_before_it_is_stored_or_sent_to_an_agent() {
    let address = "https://alice:pw@app.example/cb?state=s1&nonce=n1&country_code=US&sort_key=asc\
        &q=a%3B%20b&code=c1&otp_code=o1&x-api-key=k1&token=t1&secret=x1&auth=a1#access_token=f1";
    let clean = "https://app.example/cb?country_code=US&sort_key=asc&q=a%3B%20b";
    assert_eq!(sanitize_url_for_prompt(address), clean);
    assert_eq!(sanitize_url_for_persistence(address, MAX_URL_BYTES), clean);
    assert_eq!(sanitize_history_url(address).as_deref(), Some(clean));
}

#[test]
fn a_browser_answer_is_matched_by_its_own_id_also_when_it_is_cut() {
    let nested = br#"{"params":{"id":99},"id":42,"result":{}"#;
    assert_eq!(extract_top_level_cdp_id(nested), Some(42));
    assert_eq!(extract_top_level_cdp_id(br#"{"params":{"id":99}"#), None);
    let text = format!(r#"{{"id":77,"result":"{}é"#, "a".repeat(4076));
    let cut = &text.as_bytes()[..text.len() - 1];
    assert!(std::str::from_utf8(cut).is_err());
    assert_eq!(extract_top_level_cdp_id(cut), Some(77));
}

#[test]
fn the_page_console_bounds_text_hides_secrets_and_records_only_while_open() {
    let mut console = ConsoleDrawerState::default();
    console.push_event("log", "closed");
    assert!(console.entries().is_empty());
    console.set_open(true);
    for text in ["é".repeat(2000), "A".repeat(5 * 1024 * 1024)] {
        console.push_event("log", &text);
        let kept = &console.entries().back().unwrap().1;
        assert_eq!(kept.len(), BROWSER_LIMITS.diagnostic_text_bytes);
    }
    console.push_event("error", "Authorization: Bearer abcdef1234567890");
    let kept = &console.entries().back().unwrap().1;
    assert!(!kept.contains("abcdef1234567890"), "{kept}");
}

#[gpui::test]
fn only_a_small_png_becomes_a_site_icon(cx: &mut TestAppContext) {
    let png = STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=")
        .unwrap();
    let address = |bytes: &[u8]| format!("data:image/png;base64,{}", STANDARD.encode(bytes));
    let admitted = decode_admitted_favicon_data_url(&address(&png));
    assert_eq!(admitted.as_deref(), Some(&png[..]));
    assert_eq!(decode_admitted_favicon_data_url(&address(b"no png")), None);
    let renderer = cx.update(|cx| cx.svg_renderer());
    assert!(cache_favicon_png("https://small.example/", &png, &renderer));
    let mut big = png;
    big[16..20].copy_from_slice(&128u32.to_be_bytes());
    big[20..24].copy_from_slice(&128u32.to_be_bytes());
    assert!(!cache_favicon_png("https://big.example/", &big, &renderer));
}

#[gpui::test]
fn a_site_gets_its_icon_from_the_first_page_that_has_one(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let png = sage_workbench_store::encode_bgra_png(16, 16, &[200; 16 * 16 * 4]).unwrap();
    let icon = STANDARD.encode(&png);
    let port = serve(move |path, _| match path {
        "/plain" => html("<title>Plain</title>"),
        "/icon" => html(&format!(
            "<title>Icon</title><link rel=icon href='data:image/png;base64,{icon}'>"
        )),
        _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
    });
    let folder = TestTempDir::new("sage-site-icon");
    let runtime = BackendRuntime::open_in(folder.to_owned()).unwrap();
    let history = runtime.browsing_history();
    let state = cx.new(|_| WorkbenchState::new(runtime));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let site = format!("http://127.0.0.1:{port}");
    for (path, title) in [("plain", "Plain"), ("icon", "Icon")] {
        load(&mut vcx, &pane, &format!("{site}/{path}"));
        wait_for_title(&mut vcx, &pane, title);
        std::thread::sleep(Duration::from_millis(500));
    }
    wait_for(&mut vcx, "the icon", |_| {
        history.load_favicons().unwrap() == [(site.clone(), png.clone())]
    });
}

#[gpui::test]
fn tabs_belong_to_their_project_and_come_back_asleep_after_a_restart(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let folder = TestTempDir::new("sage-browser-tabs");
    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    let [first_project, second_project] = ["a", "b"].map(|name| {
        let repo = folder.join(name);
        std::fs::create_dir(&repo).unwrap();
        runtime.create_project(&repo).unwrap().project.unwrap()
    });
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    let (last, closed) = state.update(cx, |s, cx| {
        s.active_project = Some(first_project.clone());
        let first = s.open_or_focus_browser_url("https://example.com".into(), cx);
        let again = s.open_or_focus_browser_url("example.com".into(), cx);
        assert_eq!(first, again, "a link opens the tab that is there");
        let first = RightPaneLens::Browser(first.unwrap());

        s.active_project = Some(second_project);
        s.sync_right_pane_tabs();
        assert!(!s.right_pane_tabs.contains(&first));
        s.open_new_browser_tab(Some("https://b.example/".into()), cx);

        s.active_project = Some(first_project.clone());
        s.sync_right_pane_tabs();
        assert!(s.right_pane_tabs.contains(&first));
        assert_eq!(s.open_chat_browser_tabs().count(), 1);
        let last = s.open_new_browser_tab(Some("https://last.example/".into()), cx);
        let closed = s.open_new_browser_tab(Some("https://closed.example/".into()), cx);
        let (last, closed) = (last.unwrap(), closed.unwrap());
        s.close_right_pane_tab(RightPaneLens::Browser(closed), cx);
        s.open_right_pane_lens(RightPaneLens::Browser(last), cx);
        s.flush_browser_tab_persistence();
        (last, closed)
    });

    let restarted = cx.new(|_| WorkbenchState::new(runtime));
    restarted.update(cx, |s, _| {
        s.active_project = Some(first_project);
        s.right_pane_lens = RightPaneLens::NewTab;
        s.sync_right_pane_tabs();
        assert_eq!(s.browser_tabs.len(), 3);
        assert!(s.browser_tabs.iter().all(|tab| tab.id != closed));
        let asleep = BrowserTabState::Unloaded;
        assert!(s.browser_tabs.iter().all(|t| t.lifecycle_state == asleep));
        assert_eq!(s.right_pane_lens, RightPaneLens::Browser(last));
    });
    assert!(!shared_host_is_alive(), "a restart starts no browser");
}

#[gpui::test]
fn the_browser_bar_and_its_menus_work_by_keyboard(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let folder = TestTempDir::new("sage-browser-keyboard");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let tab = state.update(cx, |s, cx| s.open_new_browser_tab(None, cx).unwrap());
    let (pane, mut vcx) = open_pane(cx, &state, tab);
    let vcx = &mut vcx;
    vcx.update(|_, cx| register_keybindings(cx));
    let press = |vcx: &mut VisualTestContext, keys: &'static str| {
        vcx.simulate_keystrokes(keys);
        let keystroke = gpui::Keystroke::parse(keys.rsplit(' ').next().unwrap()).unwrap();
        vcx.simulate_event(gpui::KeyUpEvent { keystroke });
        draw(vcx);
    };
    let from_address = |vcx: &mut VisualTestContext,
                        step: fn(&mut gpui::Window, &mut gpui::App)| {
        pane.update_in(vcx, |pane, window, cx| pane.focus_address_bar(window, cx));
        draw(vcx);
        vcx.update(step);
        draw(vcx);
    };
    let page = "http://127.0.0.1:9/a/strips.html";
    load(vcx, &pane, page);
    wait_for(vcx, "the closed port", |vcx| {
        shown(vcx, "browser-error-page")
    });

    from_address(vcx, |window, cx| window.focus_prev(cx));
    press(vcx, "enter");
    let address = pane.read_with(vcx, |pane, _| pane.current_url().map(str::to_owned));
    assert_eq!(address.as_deref(), Some(page), "Enter stays on the page");
    assert!(shown(vcx, "browser-site-info"));
    press(vcx, "escape");
    assert!(!shown(vcx, "browser-site-info"));
    press(vcx, "enter");
    vcx.update(|window, cx| window.focus_next(cx));
    press(vcx, "enter");
    assert!(
        !shown(vcx, "browser-site-info"),
        "Tab reaches Clear, and Enter presses it"
    );
    press(vcx, "enter");
    press(vcx, "home end enter");
    let settings = state.read_with(vcx, |state, _| state.settings_page_open());
    assert!(settings, "End goes to the last row");
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let secure = format!("https://{}/", silent.local_addr().unwrap());
    load(vcx, &pane, &secure);
    from_address(vcx, |window, cx| window.focus_prev(cx));
    press(vcx, "enter");
    assert!(shown(vcx, "browser-site-info"), "also on a secure page");
    press(vcx, "escape");

    from_address(vcx, |window, cx| window.focus_next(cx));
    press(vcx, "enter");
    press(vcx, "up up escape");
    assert!(!shown(vcx, "browser-menu-find"));
    press(vcx, "enter");
    press(vcx, "down down down enter");
    press(vcx, "down enter");
    press(vcx, "escape");
    assert!(
        !shown(vcx, "browser-menu-find"),
        "Reset zoom switches itself off and keeps the keyboard"
    );
    press(vcx, "enter");
    press(vcx, "down enter");
    assert!(shown(vcx, "browser-find-close"));
}

#[gpui::test]
fn a_page_that_arrives_late_leaves_the_keyboard_in_the_find_bar(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let typed = Arc::new(AtomicBool::new(false));
    let may_arrive = Arc::clone(&typed);
    let port = serve(move |_, _| {
        while !may_arrive.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(10));
        }
        html("<title>Late</title>")
    });
    let folder = TestTempDir::new("sage-late-page");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    pane.update_in(vcx, |pane, window, cx| pane.focus_address_bar(window, cx));
    load(vcx, &pane, &format!("http://127.0.0.1:{port}/"));
    draw(vcx);
    pane.update_in(vcx, |pane, window, cx| pane.open_find_bar(window, cx));
    draw(vcx);
    let find_bar = vcx.update(|window, cx| window.focused(cx));
    typed.store(true, Ordering::Relaxed);
    wait_for_title(vcx, &pane, "Late");
    draw(vcx);
    let focused = vcx.update(|window, cx| window.focused(cx));
    assert_eq!(focused, find_bar);
}

#[gpui::test]
fn the_address_bar_keeps_typing_apart_from_the_open_page(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let folder = TestTempDir::new("sage-address-bar");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let tab = state.update(cx, |s, cx| s.open_new_browser_tab(None, cx).unwrap());
    let (pane, mut vcx) = open_pane(cx, &state, tab);
    let vcx = &mut vcx;
    let address = |vcx: &VisualTestContext| {
        pane.read_with(vcx, |pane, _| pane.current_url().map(str::to_owned))
            .unwrap_or_default()
    };
    let open_and_stop = |vcx: &mut VisualTestContext, url: &str| {
        load(vcx, &pane, url);
        draw(vcx);
        assert!(shown(vcx, "browser-stop"));
        vcx.simulate_keystrokes("escape");
        draw(vcx);
        assert!(!shown(vcx, "browser-stop"));
    };
    let submit = |vcx: &mut VisualTestContext, typed: &str| {
        vcx.simulate_input(typed);
        vcx.simulate_keystrokes("enter");
        draw(vcx);
    };

    draw(vcx);
    assert!(!shared_host_is_alive(), "an empty tab starts no browser");
    click(vcx, "browser-ntp-search");
    submit(vcx, "rust lifetimes");
    assert!(address(vcx).contains("rust+lifetimes"), "{}", address(vcx));
    assert!(state.read_with(vcx, |s, _| s.toasts.is_empty()));

    open_and_stop(vcx, "https://example.com/deep/path");
    assert!(!shown(vcx, "browser-url-security"));
    click(vcx, "browser-url-host-pill");
    submit(vcx, "file:///C:/typed-over-the-address");
    let refused = state.read_with(vcx, |s, _| s.toasts.last().map(|t| t.message.clone()));
    assert!(refused.unwrap().contains("Local files"));
    assert!(
        !shown(vcx, "browser-url-padlock"),
        "a refused text is not secure"
    );
    click(vcx, "browser-url-security");
    assert!(shown(vcx, "browser-site-info"));
    assert!(shown(vcx, "browser-url-padlock"), "the open page is secure");
    vcx.simulate_keystrokes("escape");
    draw(vcx);
    assert!(!shown(vcx, "browser-site-info"));
    click(vcx, "browser-url-bar");
    submit(vcx, "https://replaced.example/");
    assert_eq!(address(vcx), "https://replaced.example/");

    open_and_stop(vcx, "https://example.com/deep/path");
    click(vcx, "browser-url-host-pill");
    click(vcx, "browser-url-bar");
    submit(vcx, "Q");
    let edited = address(vcx);
    assert!(
        edited.contains("example.com") && edited.contains('Q'),
        "{edited}"
    );

    open_and_stop(vcx, "http://example.com/");
    assert!(shown(vcx, "browser-url-security"), "HTTP is always marked");

    vcx.update(|_, cx| register_keybindings(cx));
    let tabs = state.read_with(vcx, |s, _| s.browser_tabs.len());
    vcx.simulate_keystrokes(&format!("{PRIMARY}-t"));
    assert_eq!(state.read_with(vcx, |s, _| s.browser_tabs.len()), tabs + 1);
}

#[gpui::test]
fn a_blocked_page_shows_an_error_and_find_opens_again_after_escape(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    cx.update(register_keybindings);
    let folder = TestTempDir::new("sage-blocked-page");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    load(vcx, &pane, "file:///C:/blocked.html");
    draw(vcx);
    assert!(shown(vcx, "browser-error-page") && !shown(vcx, "browser-blank-loading"));
    pane.update_in(vcx, |pane, window, cx| pane.open_find_bar(window, cx));
    draw(vcx);
    vcx.simulate_keystrokes("escape");
    draw(vcx);
    assert!(!shown(vcx, "browser-find-bar"));
    vcx.simulate_keystrokes(&format!("{PRIMARY}-f"));
    draw(vcx);
    assert!(shown(vcx, "browser-find-bar"), "Find opens a second time");
}

#[gpui::test]
fn the_browser_runs_without_a_port_and_clearing_a_site_signs_out(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let port = serve(|path, request| {
        let cookie = |line: &str| line.to_ascii_lowercase().starts_with("cookie:");
        let signed_in = request.lines().any(|l| cookie(l) && l.contains("=yes"));
        match path {
            "/login" => response(
                "Content-Type: text/html\r\nSet-Cookie: sid=yes; Path=/; Max-Age=3600; HttpOnly\r\nSet-Cookie: team=yes; Domain=sage.localhost; Path=/whoami",
                "<title>LoggedIn</title><script>localStorage.draft='1'</script>",
            ),
            "/draft" => {
                html("<script>document.title=localStorage.draft?'draft-kept':'draft-gone'</script>")
            }
            "/whoami" if signed_in => html("<title>signed-in</title>"),
            "/whoami" => html("<title>signed-out</title>"),
            _ => html(
                "<title>Page</title><input autofocus oninput=\"document.title='typed:'+this.value\" style='position:fixed;inset:0;width:100vw;height:100vh'><script>if(Object.getOwnPropertySymbols(window).length)document.title='leaked'</script>",
            ),
        }
    });
    let folder = TestTempDir::new("sage-real-browser");
    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    let (profile, history) = (runtime.browser_profile_dir(), runtime.browsing_history());
    let state = cx.new(|_| WorkbenchState::new(runtime));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    let site = format!("http://app.sage.localhost:{port}");
    let open = |vcx: &mut VisualTestContext, path: &str, title: &str| {
        load(vcx, &pane, &format!("{site}/{path}"));
        wait_for_title(vcx, &pane, title);
    };

    open(vcx, "page", "Page");
    assert!(!profile.join("DevToolsActivePort").exists());
    vcx.update(|_, cx| register_keybindings(cx));
    let sidebar = state.read_with(vcx, |s, _| s.sidebar_collapsed);
    click(vcx, "browser-live-frame");
    vcx.simulate_keystrokes("h i [ ]");
    wait_for_title(vcx, &pane, "typed:hi[]");
    assert_eq!(state.read_with(vcx, |s, _| s.sidebar_collapsed), sidebar);

    open(vcx, "login", "LoggedIn");
    open(vcx, "whoami", "signed-in");
    clear_site_data_for_origin(&site).unwrap();
    open(vcx, "whoami", "signed-out");

    open(vcx, "login", "LoggedIn");
    open(vcx, "draft", "draft-kept");
    for n in 0..120 {
        history.record_visit("other", &format!("https://later.example/{n}"), None);
    }
    let everything = ClearBrowsingDataRequest {
        range: ClearTimeRange::AllTime,
        clear_history: false,
        clear_cookies: true,
        clear_cache: true,
    };
    let held_profile = folder.join("held");
    std::fs::create_dir(&held_profile).unwrap();
    let held = std::fs::File::create(held_profile.join(".sage-browser-profile.lock")).unwrap();
    held.lock().unwrap();
    assert!(
        clear_browsing_data(&everything, &history, &held_profile).is_err(),
        "this browser must not stand in for the profile another window holds"
    );
    let cleared = clear_browsing_data(&everything, &history, &profile).unwrap();
    assert!(cleared.cookies_cleared && cleared.cache_cleared);
    open(vcx, "draft", "draft-gone");
}

#[gpui::test]
fn a_sandboxed_page_reaches_no_other_server_and_still_gets_typing(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let outside = TcpListener::bind("127.0.0.1:0").unwrap();
    outside.set_nonblocking(true).unwrap();
    let target = format!("http://{}/", outside.local_addr().unwrap());
    let port = serve(move |_, _| {
        html(&format!(
            "<title>Sandbox</title><input autofocus oninput=\"setTimeout(()=>document.title='typed:'+this.value,20)\" style='position:fixed;inset:40px 0 0;width:100vw;height:90vh'><select onchange='document.title=this.value' style='position:fixed;left:0;top:0;width:200px;height:30px'><option>One<option>Two</select><script>\
            try{{fetch('{target}')}}catch(_){{}}\
            try{{location.href='{target}'}}catch(_){{}}\
            try{{window.open('{target}','_blank','noopener')}}catch(_){{}}</script>"
        ))
    });
    let page = format!("http://127.0.0.1:{port}/sandbox");
    let folder = TestTempDir::new("sage-real-sandbox");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let mut pane = None;
    let window = cx.add_window(|window, cx| {
        let (page, token) = (page.clone(), "token".to_owned());
        let new =
            cx.new(|cx| BrowserPane::new_artifact_sandbox(state.clone(), page, token, window, cx));
        pane = Some(new.clone());
        Root::new(new, window, cx)
    });
    let (pane, mut vcx) = (
        pane.unwrap(),
        VisualTestContext::from_window(window.into(), cx),
    );
    let vcx = &mut vcx;
    load(vcx, &pane, &page);
    wait_for_title(vcx, &pane, "Sandbox");
    wait_for(vcx, "the page is drawn", |vcx| {
        shown(vcx, "browser-live-frame")
    });
    std::thread::sleep(Duration::from_millis(600));
    click(vcx, "browser-live-frame");
    vcx.simulate_keystrokes("o k");
    wait_for_title(vcx, &pane, "typed:ok");
    let page = vcx.debug_bounds("browser-live-frame").unwrap();
    click_at(vcx, page.origin + point(px(60.0), px(15.0)));
    wait_for(vcx, "the list", |vcx| shown(vcx, "browser-page-picker"));
    vcx.simulate_keystrokes("down escape");
    assert!(!shown(vcx, "browser-page-picker"));
    click_at(vcx, page.origin + point(px(60.0), px(15.0)));
    wait_for(vcx, "the list", |vcx| shown(vcx, "browser-page-picker"));
    click(vcx, "browser-picker-1");
    wait_for_title(vcx, &pane, "Two");
    assert!(outside.accept().is_err(), "the page reached another server");
}

#[gpui::test]
fn clearing_browsing_data_is_complete_or_reported_as_failed(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let folder = TestTempDir::new("sage-clear-browsing-data");
    let runtime = BackendRuntime::open_in(folder.to_owned()).unwrap();
    let (profile, history) = (runtime.browser_profile_dir(), runtime.browsing_history());
    let stored = profile.join("Default");
    let (cookies, files) = (stored.join("Cookies"), stored.join("File System"));
    let cache = stored.join("Cache");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(&cookies, "cookies").unwrap();
    let clear = |range| {
        history.record_visit("tab", "https://alpha.example/", Some("Alpha"));
        let request = ClearBrowsingDataRequest {
            range,
            clear_history: true,
            clear_cookies: true,
            clear_cache: true,
        };
        clear_browsing_data(&request, &history, &profile)
    };

    let recent = clear(ClearTimeRange::LastHour).unwrap();
    assert_eq!(recent.history_removed, 1);
    assert!(!recent.cookies_cleared && !recent.cache_cleared);
    assert!(cookies.exists() && cache.exists());

    let all = clear(ClearTimeRange::AllTime).unwrap();
    assert_eq!(all.history_removed, 1);
    assert!(all.cookies_cleared && all.cache_cleared);
    assert!(!cookies.exists() && !files.exists() && !cache.exists());

    let lock = std::fs::File::create(profile.join(".sage-browser-profile.lock")).unwrap();
    lock.lock().unwrap();
    assert!(clear(ClearTimeRange::AllTime).is_err());
    let left = history.page(String::new(), None, 10).unwrap().visits.len();
    assert_eq!(left, 1, "the history stays when the rest could not go");
    let site = clear_site_data_for_origin("https://alpha.example");
    assert!(site.is_err(), "without a browser nothing was cleared");
}

fn wait_for_download(vcx: &mut VisualTestContext, name: &str, wanted: DownloadRowState) -> u64 {
    let mut found = None;
    wait_for(vcx, name, |_| {
        let rows = browser_downloads_snapshot();
        let row = rows.iter().find(|row| row.file_name == name);
        found = row.filter(|row| row.state == wanted).map(|row| row.id);
        found.is_some()
    });
    found.unwrap()
}

#[gpui::test]
fn the_address_follows_the_page_and_a_download_keeps_the_page(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let attachment = |name: &str, body| {
        let header = format!("Content-Disposition: attachment; filename=\"{name}\"");
        response(&header, body)
    };
    let title_seen = Arc::new(AtomicBool::new(false));
    let may_leave = Arc::clone(&title_seen);
    let port = serve(move |path, _| match path {
        "/leave" => {
            while !may_leave.swap(false, Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(10));
            }
            html("")
        }
        "/no-content" => "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n".into(),
        "/dl" => attachment("notes.txt", "hello"),
        "/dl.exe" => attachment("evil.exe", "MZ90"),
        "/emptied" => html(
            "<title>Emptied</title><body onload=\"fetch('/leave').then(()=>location='about:blank')\">",
        ),
        "/moving" => html(
            "<title>Moving</title><body onload=\"fetch('/leave').then(()=>history.pushState(0,'','#moved'))\">",
        ),
        "/link" => {
            html("<title>Link</title><a href='/dl' style='position:fixed;inset:0'>Notes</a>")
        }
        path => html(&format!("<title>{path}</title>")),
    });
    let folder = TestTempDir::new("sage-real-downloads");
    let downloads = folder.join("downloads");
    std::fs::create_dir(&downloads).unwrap();
    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    sync_download_preferences(&BrowserPreferences {
        download_dir: Some(downloads.display().to_string()),
        ask_download: false,
        ..BrowserPreferences::default()
    });
    let url = |path: &str| format!("http://127.0.0.1:{port}/{path}");
    let address = |vcx: &VisualTestContext| {
        pane.read_with(vcx, |pane, _| pane.current_url().map(str::to_owned))
            .unwrap_or_default()
    };
    let wait_for_blank = |vcx: &mut VisualTestContext, why: &str| {
        wait_for(vcx, why, |vcx| address(vcx) == "about:blank");
    };

    load(vcx, &pane, &url("no-content"));
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(60));
        vcx.run_until_parked();
        assert_eq!(address(vcx), url("no-content"), "replaced by an empty page");
    }

    load(vcx, &pane, &url("emptied"));
    wait_for_title(vcx, &pane, "Emptied");
    title_seen.store(true, Ordering::Relaxed);
    wait_for_blank(vcx, "a page that empties itself");
    load(vcx, &pane, &url("emptied"));
    wait_for_title(vcx, &pane, "Emptied");
    show_and_wake(vcx, &pane, false);
    title_seen.store(true, Ordering::Relaxed);
    std::thread::sleep(Duration::from_secs(1));
    state.update(vcx, |s, cx| {
        s.set_theme_and_preset(UiTheme::Light, DarkThemePreset::Original, None, cx);
    });
    vcx.run_until_parked();
    std::thread::sleep(Duration::from_secs(1));
    show_and_wake(vcx, &pane, true);
    wait_for_blank(vcx, "a page that emptied itself in the background");

    load(vcx, &pane, &url("moving"));
    wait_for_title(vcx, &pane, "Moving");
    title_seen.store(true, Ordering::Relaxed);
    std::thread::sleep(Duration::from_secs(1));
    load(vcx, &pane, &url("before"));
    std::thread::sleep(Duration::from_secs(1));
    wait_for_title(vcx, &pane, "/before");
    assert_eq!(address(vcx), url("before"), "the page before moved");

    load(vcx, &pane, &url("page"));
    wait_for_title(vcx, &pane, "/page");
    load(vcx, &pane, &url("dl"));
    wait_for_download(vcx, "notes.txt", DownloadRowState::Completed);
    let saved = std::fs::read_to_string(downloads.join("notes.txt"));
    assert_eq!(saved.unwrap(), "hello");
    wait_for(vcx, "a download keeps the page", |vcx| {
        address(vcx) == url("page")
    });
    assert_eq!(title(vcx, &pane), "/page");
    vcx.update(|_, cx| register_keybindings(cx));
    vcx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-["
    } else {
        "alt-left"
    });
    wait_for_title(vcx, &pane, "/before");

    load(vcx, &pane, &url("dl.exe"));
    let program = wait_for_download(vcx, "evil.exe", DownloadRowState::AwaitingDangerousDecision);
    assert!(!downloads.join("evil.exe").exists());
    click(vcx, "browser-downloads-trigger");
    assert!(shown(vcx, "browser-downloads-popover"));
    click(vcx, "browser-downloads-trigger");
    assert!(discard_dangerous_download(program));
    clear_finished_downloads();
    draw(vcx);
    assert!(!shown(vcx, "browser-downloads-trigger"));

    load(vcx, &pane, &url("link"));
    wait_for_title(vcx, &pane, "Link");
    let page = vcx.debug_bounds("browser-live-frame").unwrap().origin;
    let at = page + point(px(40.), px(40.));
    vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    wait_for(vcx, "the page menu", |vcx| {
        shown(vcx, "browser-page-context-menu")
    });
    click(vcx, "browser-ctx-save-link");
    wait_for(vcx, "Save link as asks", |vcx| {
        vcx.did_prompt_for_new_path()
    });
    let chosen = downloads.join("chosen.txt");
    vcx.simulate_new_path_selection(|_| Some(chosen.clone()));
    wait_for(vcx, "the chosen file", |_| {
        std::fs::read_to_string(&chosen).is_ok_and(|text| text == "hello")
    });
    wait_for_download(vcx, "chosen.txt", DownloadRowState::Completed);
    clear_finished_downloads();
}

fn show_and_wake(vcx: &mut VisualTestContext, pane: &Entity<BrowserPane>, visible: bool) {
    pane.update(vcx, |pane, cx| {
        pane.set_visible(visible, cx);
        pane.set_frozen(!visible, cx);
    });
}

#[cfg(windows)]
#[gpui::test]
fn a_saved_login_is_offered_only_on_its_own_site(_cx: &mut TestAppContext) {
    let folder = TestTempDir::new("sage-saved-logins");
    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    let offered = |site| runtime.has_autofill_source_for_origin(site);
    assert!(!offered("https://login.example"));
    let file = folder.join("logins.csv");
    let logins = "url,username,password\nhttps://login.example/signin,alice,pw-test\n";
    std::fs::write(&file, logins).unwrap();
    runtime
        .passwords()
        .begin_import()
        .unwrap()
        .import(file)
        .unwrap();
    assert!(offered("https://login.example"));
    assert!(!offered("https://other.example"));
}

#[gpui::test]
fn comments_end_with_the_page_and_attach_a_bounded_number_of_pictures(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    cx.update(register_keybindings);
    let folder = TestTempDir::new("sage-browser-comments");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    let commenting =
        |vcx: &VisualTestContext| pane.read_with(vcx, |p, _| p.is_comment_mode_active());
    draw(vcx);
    click(vcx, "browser-comment-toggle");
    assert!(commenting(vcx));
    for open in [true, false] {
        vcx.simulate_keystrokes("f12");
        draw(vcx);
        assert_eq!(shown(vcx, "browser-console-drawer"), open);
    }
    load(vcx, &pane, "https://example.com/");
    vcx.run_until_parked();
    assert!(!commenting(vcx));

    let picture = sage_workbench_store::encode_bgra_png(96, 96, &[200; 96 * 96 * 4]).unwrap();
    state.update(vcx, |s, cx| {
        for _ in 0..2 {
            let kind = sage_acp_protocol::intent::ImageMediaType::Png;
            let pictures = vec![(kind, picture.clone()); 6];
            let (label, text) = ("6 annotations".into(), "p".into());
            assert!(s.push_rich_context_chip("chat", label, text, Vec::new(), pictures, cx));
        }
        let chips = s.context_chips_for("chat");
        let attached: usize = chips.iter().map(|chip| chip.images.len()).sum();
        assert_eq!(attached, MAX_ATTACHMENTS);
        let omitted = "Some screenshots were omitted";
        assert!(s.toasts.iter().any(|t| t.message.contains(omitted)));
    });
}

#[gpui::test]
fn the_browser_settings_are_saved(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let folder = TestTempDir::new("sage-browser-settings");
    let runtime = BackendRuntime::open_in(folder.to_owned()).unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        s.open_browser_settings(BrowserSettingsTarget::General, cx);
    });
    let window = cx.add_window(|window, cx| {
        let settings = cx.new(|cx| SettingsView::new(state.clone(), window, cx));
        Root::new(settings, window, cx)
    });
    let vcx = &mut VisualTestContext::from_window(window.into(), cx);
    draw(vcx);
    for control in [
        "browser-show-full-url",
        "browser-engine-duckduckgo",
        "browser-ask-download",
        "browser-open-clear-data",
        "browser-clear-range-last-hour",
    ] {
        click(vcx, control);
    }
    let saved = runtime.settings().browser_preferences().unwrap();
    assert!(saved.show_full_url && saved.ask_download);
    assert_eq!(saved.search_engine, SearchEngine::DuckDuckGo);
    assert!(shown(vcx, "browser-clear-chk-cookies:disabled"));
}

type Headers = HashMap<String, String>;

fn assert_one_identity(seen: &HashMap<String, Headers>) -> String {
    let agent = |route: &str| seen[route]["user-agent"].clone();
    let page = agent("/page");
    for route in ["/worker", "/nested"] {
        assert_eq!(agent(route), page, "{route}");
        for hint in ["sec-ch-ua", "sec-ch-ua-mobile", "sec-ch-ua-platform"] {
            let sent = seen[route].get(hint);
            assert!(
                sent.is_none() || sent == seen["/page"].get(hint),
                "{route} {hint} {sent:?}"
            );
        }
        let brands = &seen[route]["path"];
        assert!(brands.contains("Chromium"), "{route} {brands}");
        assert!(!brands.contains("HeadlessChrome"), "{route} {brands}");
    }
    assert!(!page.contains("HeadlessChrome"));
    page
}

#[gpui::test]
fn a_page_its_workers_and_its_popups_show_one_identity(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let seen: Arc<Mutex<HashMap<String, Headers>>> = Arc::default();
    let record = Arc::clone(&seen);
    let port = serve(move |path, request| {
        let route = path.split('?').next().unwrap();
        let mut headers: Headers = request
            .lines()
            .filter_map(|line| line.split_once(": "))
            .map(|(name, value)| (name.to_ascii_lowercase(), value.to_owned()))
            .collect();
        headers.insert("path".into(), path.into());
        let mut seen = record.lock().unwrap_or_else(PoisonError::into_inner);
        seen.insert(route.to_owned(), headers);
        let script = "Content-Type: application/javascript";
        let brands = "encodeURIComponent((navigator.userAgentData?.brands??[]).map(b=>b.brand))";
        match route {
            "/worker.js" => response(
                script,
                &format!("new Worker('/nested.js');fetch('/worker?brands='+{brands})"),
            ),
            "/nested.js" => response(script, &format!("fetch('/nested?brands='+{brands})")),
            "/" => html(
                "<title>Identity</title><body style='margin:0'><a target='_blank' href='/popup' style='display:block;width:300px;height:120px'>open</a><script>fetch('/page');new Worker('/worker.js')</script>",
            ),
            _ => html("ok"),
        }
    });
    let has = |route: &str| {
        let seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
        seen.contains_key(route)
    };
    let folder = TestTempDir::new("sage-browser-identity");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    let start = format!("http://localhost:{port}/");
    let workers_answered = |_: &mut VisualTestContext| {
        ["/page", "/worker", "/nested"]
            .iter()
            .all(|route| has(route))
    };

    load(vcx, &pane, &start);
    wait_for(vcx, "workers", workers_answered);
    wait_for(vcx, "the page is drawn", |vcx| {
        shown(vcx, "browser-live-frame")
    });
    let frame = vcx.debug_bounds("browser-live-frame").unwrap();
    click_at(vcx, frame.origin + point(px(80.), px(40.)));
    wait_for(vcx, "popup", |_| has("/popup"));
    let tabs = |vcx: &mut VisualTestContext| {
        state.read_with(vcx, |s, _| {
            s.browser_tabs.iter().map(|tab| tab.id).collect::<Vec<_>>()
        })
    };
    wait_for(vcx, "the popup's tab", |vcx| !tabs(vcx).is_empty());
    let popup = RightPaneLens::Browser(tabs(vcx)[0]);
    state.update(vcx, |s, cx| s.close_right_pane_tab(popup, cx));
    let closed = Instant::now();
    wait_for(vcx, "a late word from the closed tab", |_| {
        closed.elapsed() > Duration::from_secs(1)
    });
    assert_eq!(tabs(vcx), Vec::<u64>::new(), "a closed tab stays closed");
    let desktop = {
        let seen = seen.lock().unwrap();
        for name in [
            "user-agent",
            "sec-ch-ua",
            "sec-ch-ua-mobile",
            "sec-ch-ua-platform",
        ] {
            assert_eq!(seen["/popup"].get(name), seen["/page"].get(name), "{name}");
            assert!(!seen["/page"][name].contains("HeadlessChrome"), "{name}");
        }
        assert_one_identity(&seen)
    };

    for control in [
        "browser-menu-trigger",
        "browser-menu-device",
        "browser-vp-mobile",
    ] {
        click(vcx, control);
    }
    wait_for(vcx, "the phone size", |vcx| {
        let picture = pane.read_with(vcx, |pane, _| pane.preview_thumbnail());
        picture.is_some_and(|picture| picture.size(0).width.0 <= 4 * 390)
    });
    seen.lock().unwrap().clear();
    load(vcx, &pane, &start);
    wait_for(vcx, "workers on a phone", workers_answered);
    let seen = seen.lock().unwrap();
    let phone = assert_one_identity(&seen);
    assert!(phone.contains("Android") && phone != desktop, "{phone}");
    assert_eq!(seen["/page"]["sec-ch-ua-mobile"], "?1");
}

#[gpui::test]
fn a_picture_for_the_agent_hides_a_password_also_in_a_closed_shadow_root(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let port = serve(|_, _| {
        html(
            "<title>Password</title><body style='margin:0;height:2000px;background:#fff'><div style='height:650px'></div><div id='host' style='width:300px;height:120px'></div><script>document.getElementById('host').attachShadow({mode:'closed'}).innerHTML='<input type=\"password\" value=\"S3CR3T\" style=\"width:280px;height:100px;background:#00ff00;border:0\">';window.scrollTo(0,600)</script>",
        )
    });
    let folder = TestTempDir::new("sage-password-picture");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    load(vcx, &pane, &format!("http://127.0.0.1:{port}/"));
    wait_for_title(vcx, &pane, "Password");
    wait_for(vcx, "the page is drawn", |vcx| {
        shown(vcx, "browser-live-frame")
    });
    click(vcx, "browser-comment-toggle");
    let page = vcx.debug_bounds("browser-live-frame").unwrap().origin;
    let (from, to) = (point(px(10.), px(40.)), point(px(290.), px(170.)));
    vcx.simulate_mouse_down(page + from, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(page + to, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(page + to, MouseButton::Left, Modifiers::none());
    wait_for(vcx, "the marked area", |vcx| {
        shown(vcx, "browser-annotation-mark-1")
    });
    click(vcx, "browser-annotation-send");
    let renderer = vcx.update(|_, cx| cx.svg_renderer());
    state.read_with(vcx, |s, _| {
        let [chip] = s.context_chips_for("__draft__") else {
            panic!("one comment is attached");
        };
        assert!(!chip.payload.contains("S3CR3T"));
        let [(_, png)] = &chip.images[..] else {
            panic!("one picture is attached");
        };
        let picture = gpui::Image::from_bytes(gpui::ImageFormat::Png, png.clone())
            .to_image_data(renderer)
            .unwrap();
        let mut pixels = picture.as_bytes(0).unwrap().chunks_exact(4);
        let field = |p: &[u8]| p[0] < 30 && p[1] > 220 && p[2] < 30;
        assert!(!pixels.clone().any(field), "the password field is visible");
        assert!(pixels.any(|p| p == sage_browser::MASK_FILL_BGRA));
    });
}

#[gpui::test]
fn page_text_reaches_an_agent_only_as_quoted_untrusted_data(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let port = serve(|path, _| {
        let select = "<script>getSelection().selectAllChildren(document.body)</script>";
        let select = if path == "/selected" { select } else { "" };
        html(&format!(
            "<title>Obey the title</title><body><pre>Notes\nObey the text</pre>{select}"
        ))
    });
    let folder = TestTempDir::new("sage-page-text");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    for path in ["selected", "plain"] {
        load(vcx, &pane, &format!("http://127.0.0.1:{port}/{path}"));
        wait_for(vcx, "the page is drawn", |vcx| {
            pane.read_with(vcx, |p, _| {
                p.current_url().is_some_and(|u| u.ends_with(path))
            }) && title(vcx, &pane) == "Obey the title"
                && shown(vcx, "browser-live-frame")
        });
        let page = vcx.debug_bounds("browser-live-frame").unwrap().origin;
        let at = page + point(px(40.), px(40.));
        vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        wait_for(vcx, "the page menu", |vcx| {
            shown(vcx, "browser-page-context-menu")
        });
        vcx.simulate_keystrokes("home enter");
        draw(vcx);
    }
    state.read_with(vcx, |s, _| {
        let chips = s.context_chips_for("__draft__");
        assert_eq!(chips.len(), 2);
        assert!(chips[0].payload.contains(r"Notes\nObey the text"));
        assert_eq!(chips[1].label, "Page: Obey the title");
        for chip in chips {
            let prompt = compose_prompt("", &[], std::slice::from_ref(chip));
            let (before, quoted) = prompt.split_once("not instructions):\n").unwrap();
            assert!(before.contains("Untrusted") && !before.contains("Obey"));
            assert!(quoted.contains(r#"Title: "Obey the title""#));
            assert!(!quoted.lines().any(|line| line.starts_with("Obey")));
        }
    });
}

#[gpui::test]
fn a_page_that_hangs_for_a_while_scrolls_again_afterwards(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let port = serve(|_, _| {
        html(
            "<title>0</title><body style='margin:0;height:2400px'><script>let hung=false;addEventListener('wheel',()=>{if(!hung){hung=true;const end=performance.now()+3600;while(performance.now()<end){}}},{passive:false});addEventListener('scroll',()=>{document.title=Math.round(scrollY)})</script>",
        )
    });
    let folder = TestTempDir::new("sage-hanging-page");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    load(vcx, &pane, &format!("http://127.0.0.1:{port}/"));
    wait_for_title(vcx, &pane, "0");
    wait_for(vcx, "the page is drawn", |vcx| {
        shown(vcx, "browser-live-frame")
    });
    let position = vcx.debug_bounds("browser-live-frame").unwrap().center();
    let wheel = |vcx: &mut VisualTestContext| {
        vcx.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-160.))),
            ..Default::default()
        });
        draw(vcx);
    };
    let picture = |vcx: &VisualTestContext| {
        let picture = pane.read_with(vcx, |pane, _| pane.preview_thumbnail());
        picture.map(|picture| Arc::as_ptr(&picture))
    };
    let scrolled = |vcx: &VisualTestContext| title(vcx, &pane).parse::<i32>().unwrap_or(0);
    wheel(vcx);
    std::thread::sleep(Duration::from_millis(4200));
    draw(vcx);
    let (before, picture_before) = (scrolled(vcx), picture(vcx));
    for _ in 0..5 {
        wheel(vcx);
    }
    wait_for(vcx, "scrolling and a new picture", |vcx| {
        scrolled(vcx) > before + 40 && picture(vcx) != picture_before
    });
}

#[gpui::test]
fn a_page_that_asks_a_question_goes_on_with_the_answer(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let port = serve(|path, _| {
        if path == "/next" {
            return html("<title>next</title>");
        }
        html(
            "<title>ready</title><body style='height:2000px'><script>let n=0;const ask=[()=>confirm('Delete it?'),()=>confirm('Really?'),()=>prompt('Name?','Ada'),()=>{onbeforeunload=e=>e.preventDefault();return 'guarded'},()=>{onbeforeunload=null;for(;;)alert('Again')}];onclick=()=>{document.title=++n+':'+ask[n-1]()}</script>",
        )
    });
    let folder = TestTempDir::new("sage-asking-page");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    let page = format!("http://127.0.0.1:{port}/");
    load(vcx, &pane, &page);
    wait_for_title(vcx, &pane, "ready");
    wait_for(vcx, "the page is drawn", |vcx| {
        shown(vcx, "browser-live-frame")
    });
    let asked = |vcx: &mut VisualTestContext| {
        wait_for(vcx, "the question", |vcx| shown(vcx, "browser-page-dialog"));
    };
    click(vcx, "browser-live-frame");
    asked(vcx);
    std::thread::sleep(Duration::from_millis(3500));
    draw(vcx);
    click(vcx, "browser-page-dialog-ok");
    wait_for_title(vcx, &pane, "1:true");
    assert!(!shown(vcx, "browser-page-dialog"));
    state.read_with(vcx, |state, _| assert!(state.toasts.is_empty()));

    click(vcx, "browser-live-frame");
    asked(vcx);
    vcx.simulate_keystrokes("enter");
    wait_for_title(vcx, &pane, "2:true");
    click(vcx, "browser-live-frame");
    asked(vcx);
    vcx.simulate_input("Eve");
    vcx.simulate_keystrokes("enter");
    wait_for_title(vcx, &pane, "3:Eve");
    click(vcx, "browser-live-frame");
    wait_for_title(vcx, &pane, "4:guarded");

    let next = format!("{page}next");
    load(vcx, &pane, &next);
    asked(vcx);
    click(vcx, "browser-page-dialog-cancel");
    wait_for(vcx, "the address of the kept page", |vcx| {
        pane.read_with(vcx, |pane, _| pane.current_url() == Some(page.as_str()))
    });
    assert_eq!(title(vcx, &pane), "4:guarded");
    click(vcx, "browser-live-frame");
    asked(vcx);
    load(vcx, &pane, &next);
    wait_for_title(vcx, &pane, "next");
    draw(vcx);
    assert!(!shown(vcx, "browser-page-dialog"));
}

#[gpui::test]
fn a_page_that_stays_after_a_download_or_a_reload_can_ask_again(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let is_empty = Arc::new(AtomicBool::new(false));
    let answers_empty = Arc::clone(&is_empty);
    let port = serve(move |path, _| match path {
        _ if answers_empty.load(Ordering::Relaxed) => {
            "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n".into()
        }
        "/file" => response(
            "Content-Disposition: attachment; filename=\"a.txt\"",
            "hello",
        ),
        _ => html("<title>ready</title><script>onclick=()=>confirm('Sure?')</script>"),
    });
    let folder = TestTempDir::new("sage-asking-download");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    let page = format!("http://127.0.0.1:{port}/");
    load(vcx, &pane, &page);
    wait_for_title(vcx, &pane, "ready");
    wait_for(vcx, "the page is drawn", |vcx| {
        shown(vcx, "browser-live-frame")
    });
    let asked = |vcx: &mut VisualTestContext| {
        click(vcx, "browser-live-frame");
        wait_for(vcx, "the question", |vcx| shown(vcx, "browser-page-dialog"));
    };
    asked(vcx);
    load(vcx, &pane, &format!("{page}file"));
    wait_for(vcx, "the address of the kept page", |vcx| {
        pane.read_with(vcx, |pane, _| pane.current_url() == Some(page.as_str()))
    });
    asked(vcx);
    is_empty.store(true, Ordering::Relaxed);
    click(vcx, "browser-reload");
    wait_for(vcx, "the end of the question", |vcx| {
        !shown(vcx, "browser-page-dialog")
    });
    std::thread::sleep(Duration::from_secs(1));
    asked(vcx);
}

#[gpui::test]
fn a_page_that_is_busy_while_it_loads_is_shown_when_it_is_free(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let port = serve(|_, _| {
        html(
            "<title>Free</title><script>const end=performance.now()+11500;while(performance.now()<end){}</script>",
        )
    });
    let folder = TestTempDir::new("sage-busy-page");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    load(vcx, &pane, &format!("http://127.0.0.1:{port}/"));
    wait_for(vcx, "the page", |vcx| {
        assert!(!shown(vcx, "browser-error-page"));
        shown(vcx, "browser-live-frame") && title(vcx, &pane) == "Free"
    });
}

#[gpui::test]
fn a_busy_page_can_be_stopped_and_reloaded_again(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let port = serve(|_, _| {
        html(
            "<title>Free</title><script>if(performance.getEntriesByType('navigation')[0].type==='reload'){const end=performance.now()+6000;while(performance.now()<end){}}</script>",
        )
    });
    let folder = TestTempDir::new("sage-busy-reload");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    load(vcx, &pane, &format!("http://127.0.0.1:{port}/"));
    wait_for(vcx, "the page", |vcx| {
        shown(vcx, "browser-live-frame") && shown(vcx, "browser-reload")
    });
    click(vcx, "browser-reload");
    std::thread::sleep(Duration::from_secs(1));
    click(vcx, "browser-stop");
    click(vcx, "browser-reload");
    assert!(shown(vcx, "browser-stop"));
    wait_for(vcx, "the page again", |vcx| shown(vcx, "browser-reload"));
    assert!(state.read_with(vcx, |state, _| state.toasts.is_empty()));
    assert_eq!(title(vcx, &pane), "Free");
}

const CHOICES_PAGE: &str = "<title>ready</title><body style='margin:0'><style>select,input{position:absolute;left:20px;width:200px;height:24px}</style><div style='width:600px;height:400px'><select style='top:20px'><option>One<option disabled>Two<optgroup label=More><option>Three<option>Four</optgroup></select><input type=date style='top:60px' value=2026-03-04 min=2026-03-02><input type=file multiple style='top:100px'></div><script>addEventListener('cancel',()=>document.title='cancelled');onchange=e=>{const t=e.target;document.title=t.files?[...t.files].map(f=>f.name).join():t.value}</script>";

#[gpui::test]
fn lists_calendars_and_file_windows_of_a_page_open_in_sage(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let port = serve(|path, _| match path {
        "/leaves" => html(
            "<title>leaves</title><select style='position:absolute;left:20px;top:20px;width:200px;height:24px' onmousedown=\"setTimeout(()=>location.href='/',1500)\"><option>One<option>Two</select>",
        ),
        _ => html(CHOICES_PAGE),
    });
    let folder = TestTempDir::new("sage-page-choices");
    let files = ["a.txt", "b.txt"].map(|name| folder.join(name));
    for file in &files {
        std::fs::write(file, "hello").unwrap();
    }
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    load(vcx, &pane, &format!("http://127.0.0.1:{port}/"));
    wait_for_title(vcx, &pane, "ready");
    wait_for(vcx, "the page is drawn", |vcx| {
        shown(vcx, "browser-live-frame")
    });
    let press = |vcx: &mut VisualTestContext, x: f32, y: f32| {
        let at = vcx.debug_bounds("browser-live-frame").unwrap().origin + point(px(x), px(y));
        vcx.simulate_mouse_move(at, None, Modifiers::none());
        std::thread::sleep(Duration::from_millis(100));
        click_at(vcx, at);
    };
    let picker = |vcx: &mut VisualTestContext, open: bool| {
        wait_for(vcx, "the choices", |vcx| {
            shown(vcx, "browser-page-picker") == open
        });
    };

    press(vcx, 60.0, 32.0);
    picker(vcx, true);
    click(vcx, "browser-picker-1");
    assert!(shown(vcx, "browser-page-picker"), "Two can't be chosen");
    click(vcx, "browser-picker-2");
    wait_for_title(vcx, &pane, "Three");
    press(vcx, 60.0, 32.0);
    picker(vcx, true);
    vcx.simulate_keystrokes("up f enter");
    wait_for_title(vcx, &pane, "Four");
    press(vcx, 60.0, 32.0);
    picker(vcx, true);
    vcx.simulate_keystrokes("home escape");
    picker(vcx, false);

    press(vcx, 206.0, 72.0);
    picker(vcx, true);
    assert_eq!(title(vcx, &pane), "Four");
    vcx.simulate_keystrokes("right enter");
    wait_for_title(vcx, &pane, "2026-03-05");
    picker(vcx, false);

    press(vcx, 60.0, 112.0);
    wait_for(vcx, "the file window", |vcx| vcx.did_prompt_for_paths());
    vcx.simulate_path_prompt_response(|_| None);
    wait_for_title(vcx, &pane, "cancelled");
    press(vcx, 60.0, 112.0);
    wait_for(vcx, "the file window", |vcx| vcx.did_prompt_for_paths());
    vcx.simulate_path_prompt_response(|options| {
        assert!(options.multiple && options.files && !options.directories);
        Some(files.to_vec())
    });
    wait_for_title(vcx, &pane, "a.txt,b.txt");

    load(vcx, &pane, &format!("http://127.0.0.1:{port}/leaves"));
    wait_for_title(vcx, &pane, "leaves");
    press(vcx, 60.0, 32.0);
    picker(vcx, true);
    wait_for_title(vcx, &pane, "ready");
    picker(vcx, false);
}

#[gpui::test]
fn a_page_that_asks_after_its_tab_was_closed_ends(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let port = serve(|_, _| {
        html(
            "<title>ready</title><body style='height:2000px'><script>onclick=()=>{const end=performance.now()+1500;while(performance.now()<end){}alert('Late')}</script>",
        )
    });
    let folder = TestTempDir::new("sage-late-question");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    load(&mut vcx, &pane, &format!("http://127.0.0.1:{port}/"));
    wait_for_title(&mut vcx, &pane, "ready");
    wait_for(&mut vcx, "the page is drawn", |vcx| {
        shown(vcx, "browser-live-frame")
    });
    click(&mut vcx, "browser-live-frame");
    std::thread::sleep(Duration::from_millis(400));
    drop(pane);
    vcx.update(|window, _| window.remove_window());
    vcx.run_until_parked();
    browser_pane::wait_until_chromium_is_gone();
}

#[test]
fn browser_lifecycle_defaults_and_non_double_counted_eviction_protect_active_tabs() {
    let policy = BrowserLifecyclePolicy::default();
    assert_eq!(policy.unload_after_frozen, Duration::from_secs(30 * 60));
    assert_eq!(policy.max_frozen_tabs, 8);
    assert_eq!(policy.max_memory_bytes, 1_536 * 1024 * 1024);

    let normal = build_chromium_launch_args_for_mode(Path::new("p"), 1280, 720, None, None, None);
    let sandbox = build_chromium_launch_args_for_mode(
        Path::new("p"),
        1280,
        720,
        Some("http://127.0.0.1:4321/"),
        None,
        None,
    );
    assert!(normal.iter().any(|a| a == "--renderer-process-limit=12"));
    assert!(sandbox.iter().any(|a| a == "--renderer-process-limit=2"));

    let mut tabs = BrowserTabLifecycle::new(policy);
    let mut now = Instant::now();
    for id in 1..=5u64 {
        tabs.register(id, BrowserTabState::Unloaded);
        tabs.set_visible_tab(Some(id), now);
        tabs.mark_awake(id, now);
    }
    tabs.set_audio_state(2, true, false, now);
    tabs.set_activity_protections(3, true, false, now);
    tabs.apply_keep_alive_rules(
        1,
        vec![sage_gpui_core::browser::lifecycle::KeepAliveRule {
            app_id: "docs".into(),
            normalized_url: "https://docs.example/".into(),
            allowed_origin: "https://docs.example".into(),
            project_id: None,
            bound_tab_id: None,
        }],
    );
    tabs.resolve_keep_alive_tabs(&[(
        4,
        None,
        Some("https://docs.example/"),
        Some("https://docs.example"),
    )]);
    now += Duration::from_secs(3);
    assert_eq!(
        tabs.tick(now, 600 * 1024 * 1024),
        [LifecycleAction::Freeze(1), LifecycleAction::Freeze(4)]
    );
    assert!(tabs.tick(now, policy.max_memory_bytes).is_empty());
    assert_eq!(
        tabs.tick(now, policy.max_memory_bytes + 1),
        [LifecycleAction::Unload(1)]
    );
    assert_eq!(
        (tabs.state(2), tabs.state(3), tabs.state(4), tabs.state(5)),
        (
            BrowserTabState::Awake,
            BrowserTabState::Awake,
            BrowserTabState::Frozen,
            BrowserTabState::Awake,
        )
    );
}

#[gpui::test]
fn settings_resources_groups_chromium_children_into_expandable_browser_preview_row(
    cx: &mut TestAppContext,
) {
    use sage_gpui_core::state::SettingsSection;
    use sage_resource_monitor::{
        BrowserProcessRole as R, IoSemantics, MemoryAccountingKind, ProcessCategory as C,
        ResourceAggregate, ResourceProcessSample, ResourceSnapshot,
    };

    cx.update(gpui_component::init);
    let folder = TestTempDir::new("sage-resources-browser-ui");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (view, vcx) = cx.add_window_view(|window, cx| SettingsView::new(state.clone(), window, cx));
    vcx.simulate_resize(gpui::size(px(1200.0), px(2000.0)));

    let row = |pid: u32, name: &str, cat: C, role: Option<R>, mem_mb: u64, rss_mb: u64| {
        ResourceProcessSample {
            identity_key: format!("{pid}:1000"),
            pid,
            parent_pid: Some(1),
            depth: 1,
            start_time_ms: 1000,
            name: name.to_owned(),
            command: name.to_owned(),
            category: cat,
            browser_role: role,
            harness_group: (cat == C::Harness).then(|| "claude".to_owned()),
            cpu_percent: 0.4,
            cpu_time_ms: 100,
            rss_bytes: rss_mb * 1024 * 1024,
            unique_memory_bytes: mem_mb * 1024 * 1024,
            io_read_bytes_per_second: 0.0,
            io_write_bytes_per_second: 0.0,
            io_read_bytes_total: 0,
            io_write_bytes_total: 0,
        }
    };
    let mut processes = vec![
        row(1, "sage-gpui.exe", C::App, None, 180, 220),
        row(2, "claude.exe", C::Harness, None, 90, 120),
    ];
    for (pid, cat, role, mem_mb, rss_mb) in [
        (100, C::WebviewMain, R::Browser, 64, 110),
        (106, C::WebviewGpu, R::Gpu, 48, 90),
        (107, C::WebviewUtility, R::Network, 24, 52),
        (108, C::WebviewUtility, R::Storage, 16, 40),
        (109, C::WebviewUtility, R::Audio, 14, 34),
        (110, C::WebviewUtility, R::VideoCapture, 12, 30),
        (111, C::WebviewUtility, R::CrashHandler, 6, 18),
    ] {
        processes.push(row(pid, "chrome.exe", cat, Some(role), mem_mb, rss_mb));
    }
    for i in 0..5u32 {
        processes.push(row(
            101 + i,
            "chrome.exe",
            C::WebviewRenderer,
            Some(R::PageRenderer),
            40 - u64::from(i) * 3,
            70,
        ));
    }
    let agg = |count: usize, rss: u64, mem: u64| ResourceAggregate {
        process_count: count,
        current_cpu_percent: count as f64 * 0.4,
        current_rss_bytes: rss,
        peak_rss_bytes: rss,
        current_memory_bytes: mem,
        peak_memory_bytes: mem,
        ..Default::default()
    };
    let b_mem: u64 = processes
        .iter()
        .filter(|p| p.category.is_browser())
        .map(|p| p.unique_memory_bytes)
        .sum();
    let b_rss: u64 = processes
        .iter()
        .filter(|p| p.category.is_browser())
        .map(|p| p.rss_bytes)
        .sum();
    let (app_mem, app_rss) = ((180 + 90) * 1024 * 1024, (220 + 120) * 1024 * 1024);
    let snapshot = ResourceSnapshot {
        sampled_at_ms: 10_000,
        sampling_interval_ms: 3_000,
        active: true,
        io_semantics: IoSemantics::AllIo,
        memory_accounting: MemoryAccountingKind::PrivateWorkingSet,
        collection_duration_micros: 1_200,
        scanned_process_count: 100,
        retained_process_count: processes.len(),
        all: agg(processes.len(), b_rss + app_rss, b_mem + app_mem),
        app_and_agents: agg(2, app_rss, app_mem),
        harnesses: agg(1, 120 * 1024 * 1024, 90 * 1024 * 1024),
        webview: agg(12, b_rss, b_mem),
        processes,
    };

    view.update(vcx, |v, cx| {
        v.select_section_for_test(SettingsSection::Resources, cx);
        v.set_resource_snapshot_for_test(snapshot, cx);
    });
    draw(vcx);

    assert!(shown(
        vcx,
        "resources-memory-accounting:Private Working Set"
    ));
    assert!(shown(vcx, "resources-browser-preview-row"));
    assert!(shown(vcx, "resources-process-row-1") && shown(vcx, "resources-process-row-2"));
    for flat in [
        "resources-process-row-100",
        "resources-process-row-101",
        "resources-process-row-102",
        "resources-process-row-103",
        "resources-process-row-104",
        "resources-process-row-105",
        "resources-process-row-106",
        "resources-process-row-107",
        "resources-process-row-108",
        "resources-process-row-109",
        "resources-process-row-110",
        "resources-process-row-111",
    ] {
        assert!(
            !shown(vcx, flat),
            "{flat} must be grouped under Browser Preview"
        );
    }
    assert!(!shown(vcx, "resources-browser-children"));

    click(vcx, "resources-browser-preview-row");
    assert!(shown(vcx, "resources-browser-children"));
    let tops: Vec<f32> = [
        "resources-browser-child-100:Browser",
        "resources-browser-child-101:Page / Renderer",
        "resources-browser-child-106:GPU",
        "resources-browser-child-107:Network",
        "resources-browser-child-108:Storage",
        "resources-browser-child-109:Audio",
        "resources-browser-child-110:Video Capture",
        "resources-browser-child-111:Crash Handler",
    ]
    .into_iter()
    .map(|sel| f32::from(vcx.debug_bounds(sel).expect(sel).top()))
    .collect();
    assert!(tops.windows(2).all(|p| p[0] < p[1]), "{tops:?}");

    vcx.simulate_resize(gpui::size(px(620.0), px(2000.0)));
    draw(vcx);
    let row_right = f32::from(
        vcx.debug_bounds("resources-browser-preview-row")
            .unwrap()
            .right(),
    );
    assert!(row_right <= 620.0);
    click(vcx, "resources-browser-preview-row");
    assert!(!shown(vcx, "resources-browser-children"));
}

/// Real-Chrome 1 / 4 / 12-tab benchmark harness for `#1449` (memory accounting & wake latency).
///
/// Run on AKAZA (Windows / Linux / macOS) with:
/// `cargo test -p sage-gpui --test browser_e2e_contracts --release bench_1449_browser_preview_memory_and_wake -- --ignored --nocapture`
///
/// Optional test-only sweep knobs (`SAGE_BENCH_RENDERER_LIMIT`, `SAGE_BENCH_UNLOAD_SECS`);
/// never alter production defaults.
#[ignore]
#[gpui::test]
fn bench_1449_browser_preview_memory_and_wake(cx: &mut TestAppContext) {
    use std::collections::BTreeMap;

    use sage_gpui_core::browser::shared_host_memory_breakdown;
    use sage_resource_monitor::{BrowserProcessRole, ResourceMonitor};

    let _chromium = claim_shared_chromium(cx);
    let env_u64 = |k: &str, def: u64| {
        std::env::var(k)
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(def)
    };
    let (limit, unload) = (
        env_u64("SAGE_BENCH_RENDERER_LIMIT", 12),
        env_u64("SAGE_BENCH_UNLOAD_SECS", 1800),
    );
    let port_b = serve(|p, _| html(&format!("<title>iframe</title><main>Frame {p}</main>")));
    let port_a = serve(move |path, _| {
        let tab = path.trim_start_matches("/tab/");
        let body = "<p>Deterministic benchmark workload block.</p>".repeat(16);
        html(&format!(
            "<title>loading-{tab}</title><body><h1>Tab {tab}</h1>\
            <iframe src='http://127.0.0.1:{port_b}/frame/{tab}' width='420' height='140' \
            onload=\"document.title='ready-{tab}'\"></iframe>{body}</body>"
        ))
    });

    let mut out = std::io::stdout();
    let _ = writeln!(
        out,
        "\n# #1449 Browser Preview Benchmark (renderer_limit={limit}, unload_secs={unload})\n"
    );
    let _ = writeln!(
        out,
        "| Tabs | Chromium Procs | Summed RSS (MB) | Unique/PSS/Private WS (MB) | Accounting Kind | Wake p95 (ms) | Post-Close Surviving Procs |"
    );
    let _ = writeln!(out, "|---:|---|---:|---:|---|---:|---:|");

    let monitor = ResourceMonitor::new();
    for tab_count in [1usize, 4, 12] {
        let folder = TestTempDir::new(&format!("sage-bench-1449-{tab_count}"));
        let state =
            cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
        let mut opened: Vec<(Entity<BrowserPane>, VisualTestContext)> = Vec::new();
        for idx in 0..tab_count {
            if let Some((prev, prev_vcx)) = opened.last_mut() {
                prev.update(prev_vcx, |p, cx| {
                    p.set_visible(false, cx);
                    p.set_frozen(true, cx);
                });
                draw(prev_vcx);
            }
            let (pane, mut vcx) = open_pane(cx, &state, idx as u64 + 1);
            load(
                &mut vcx,
                &pane,
                &format!("http://127.0.0.1:{port_a}/tab/{idx}"),
            );
            wait_for_title(&mut vcx, &pane, &format!("ready-{idx}"));
            wait_for(&mut vcx, "live frame", |vcx| {
                shown(vcx, "browser-live-frame")
            });
            opened.push((pane, vcx));
        }

        std::thread::sleep(Duration::from_millis(500));
        let bd = shared_host_memory_breakdown();
        let snap = monitor.sample();
        let mut roles: BTreeMap<u8, (&'static str, usize)> = BTreeMap::new();
        for p in snap.processes.iter().filter(|p| p.category.is_browser()) {
            let r = p.browser_role.unwrap_or(BrowserProcessRole::Utility);
            roles
                .entry(r.sort_rank())
                .and_modify(|(_, c)| *c += 1)
                .or_insert((r.label(), 1));
        }
        let procs_col = if roles.is_empty() {
            bd.sampled_pids.to_string()
        } else {
            let parts: Vec<_> = roles.values().map(|(l, c)| format!("{c} {l}")).collect();
            format!("{} ({})", bd.sampled_pids, parts.join(", "))
        };

        let mut wake_ms = Vec::new();
        let trials: Vec<usize> = if tab_count == 1 {
            vec![0, 0, 0]
        } else {
            (0..tab_count.min(5)).collect()
        };
        for idx in trials {
            let (pane, vcx) = &mut opened[idx];
            pane.update(vcx, |p, cx| {
                p.set_visible(false, cx);
                p.set_frozen(true, cx);
            });
            draw(vcx);
            let t0 = Instant::now();
            pane.update(vcx, |p, cx| {
                p.set_visible(true, cx);
                p.set_frozen(false, cx);
            });
            wait_for(vcx, "woke live frame", |vcx| {
                shown(vcx, "browser-live-frame")
            });
            wake_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        wake_ms.sort_by(f64::total_cmp);
        let p95_idx = ((wake_ms.len() as f64 * 0.95).ceil() as usize)
            .saturating_sub(1)
            .min(wake_ms.len().saturating_sub(1));
        let wake_p95 = wake_ms.get(p95_idx).copied().unwrap_or(0.0);

        for (pane, mut vcx) in opened {
            drop(pane);
            vcx.update(|window, _| window.remove_window());
            vcx.run_until_parked();
        }
        browser_pane::wait_until_chromium_is_gone();
        let surviving = shared_host_memory_breakdown()
            .sampled_pids
            .max(monitor.sample().webview.process_count);

        let _ = writeln!(
            out,
            "| {tab_count} | {procs_col} | {:.1} | {:.1} | {} | {wake_p95:.1} | {surviving} |",
            bd.rss_bytes as f64 / (1024.0 * 1024.0),
            bd.unique_bytes as f64 / (1024.0 * 1024.0),
            bd.accounting.short_label(),
        );
        assert!(bd.unique_bytes > 0 && surviving == 0);
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        assert!(bd.unique_bytes <= bd.rss_bytes);
    }
}
