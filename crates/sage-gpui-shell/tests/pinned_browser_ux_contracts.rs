mod browser_pane;

use std::fs;
use std::time::{Duration, Instant};

use browser_pane::*;
use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext, px, size};
use gpui_component::Root;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::project::ProjectSummary;
use sage_gpui_chat::agent::AgentView;
use sage_gpui_core::browser::lifecycle::KeepAliveRule;
use sage_gpui_core::browser::{
    BrowserLifecyclePolicy, BrowserPane, BrowserSnapshotCache, BrowserTabLifecycle,
    BrowserTabState, LifecycleAction, MAX_DISK_FILES, MAX_RAM_BYTES, MAX_RAM_ENTRIES,
    MAX_SNAPSHOT_JPEG_BYTES, SnapshotKey, SnapshotRecord, match_pinned_app, origin_of_url,
    scrub_origin_snapshots, shared_host_is_alive_or_launching, snapshot_clear_generation,
    write_pinned_to_disk_checked,
};
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{BrowserTabMeta, BrowserTabMetaPatch, RightPaneLens, WorkbenchState};
use sage_gpui_core::terminal::TerminalDock;
use sage_gpui_shell::shell::WorkbenchView;
use sage_test_support::TestTempDir;
use sage_workbench_store::{
    PINNED_APPS_FILE_NAME, PinnedAppScope, UiTheme, encode_bgra_snapshot_jpeg,
};

fn project(id: &str) -> ProjectSummary {
    ProjectSummary {
        id: id.into(),
        name: id.into(),
        roots: Vec::new(),
        is_internal: false,
    }
}

fn state_in_project(runtime: &BackendRuntime, id: &str) -> WorkbenchState {
    let mut state = WorkbenchState::new(runtime.clone());
    state.window_mode = WorkbenchWindowMode::Agent;
    state.active_project = Some(project(id));
    state
}

fn close_window(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.remove_window());
    vcx.run_until_parked();
}

fn small_jpeg() -> Vec<u8> {
    encode_bgra_snapshot_jpeg(&[0x77; 4], 1, 1, 1, MAX_SNAPSHOT_JPEG_BYTES).unwrap()
}

fn snapshot(url: &str, jpeg: Vec<u8>) -> SnapshotRecord {
    SnapshotRecord {
        jpeg: jpeg.into(),
        url: url.into(),
        origin: origin_of_url(url).unwrap_or_default(),
        dark_mode: true,
        viewport_width: 800,
        viewport_height: 600,
        draw_width: 800.,
        draw_height: 600.,
        edge_bg: None,
        updated_at_ms: 1,
    }
}

#[gpui::test]
fn a_broken_identity_cache_is_replaced_and_a_good_one_is_reused(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let port = serve(|path, _| match path {
        "/app" => html(
            "<title>Starting</title><script>history.replaceState(null,'','/app#start');addEventListener('DOMContentLoaded',()=>{document.title='Started'})</script>",
        ),
        _ => html("<title>Page</title>"),
    });
    let folder = TestTempDir::new("sage-browser-identity-cache");
    let mut saved = String::new();
    for (case, probes) in [("new", 1), ("reused", 0), ("broken", 1), ("a folder", 1)] {
        let profile = folder.join(case);
        let cache = profile.join("browser-profile/.sage-client-identity.json");
        fs::create_dir_all(cache.parent().unwrap()).unwrap();
        match case {
            "reused" => fs::write(&cache, &saved).unwrap(),
            "broken" => fs::write(&cache, "{broken").unwrap(),
            "a folder" => fs::create_dir(&cache).unwrap(),
            _ => {}
        }
        let runtime = BackendRuntime::open_in(profile).unwrap();
        let state = cx.new(|_| WorkbenchState::new(runtime));
        let (pane, mut vcx) = open_pane(cx, &state, 1);
        let vcx = &mut vcx;
        let before = BrowserPane::identity_live_probe_count();
        load(vcx, &pane, &format!("http://127.0.0.1:{port}/"));
        wait_for_title(vcx, &pane, "Page");
        let probed = BrowserPane::identity_live_probe_count() - before;
        assert_eq!(probed, probes, "{case}");
        if case == "new" {
            saved = fs::read_to_string(&cache).unwrap();
        }
        if case == "reused" {
            load(vcx, &pane, &format!("http://127.0.0.1:{port}/app"));
            wait_for_title(vcx, &pane, "Started");
            pane.update(vcx, |pane, cx| {
                pane.set_visible(false, cx);
                pane.set_frozen(true, cx);
            });
            vcx.simulate_resize(size(px(540.), px(700.)));
            draw(vcx);
            std::thread::sleep(Duration::from_millis(80));
            let streams = BrowserPane::screencast_start_count();
            let captures = |vcx: &VisualTestContext| {
                pane.read_with(vcx, |pane, _| pane.screenshot_capture_count())
            };
            let captured = captures(vcx);
            pane.update(vcx, |pane, cx| {
                pane.set_visible(true, cx);
                pane.set_frozen(false, cx);
            });
            wait_for(vcx, "a picture after waking", |vcx| {
                captures(vcx) > captured
            });
            std::thread::sleep(Duration::from_millis(150));
            vcx.run_until_parked();
            assert_eq!(captures(vcx), captured + 1);
            assert_eq!(BrowserPane::screencast_start_count(), streams + 1);
        }
        drop(pane);
        close_window(vcx);
        cx.run_until_parked();
        wait_until_chromium_is_gone();
    }
}

#[gpui::test]
fn closing_the_last_browser_tab_ends_chromium_and_the_layout_is_kept(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let port = serve(|_, _| html("<title>Page</title>"));
    let folder = TestTempDir::new("sage-last-browser-tab");
    let runtime = BackendRuntime::open_in(folder.to_owned()).unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    let window = cx.add_window(|window, cx| {
        let terminal = cx.new(|cx| TerminalDock::new(state.clone(), window, cx));
        let agent = cx.new(|cx| AgentView::new(state.clone(), terminal, window, cx));
        Root::new(agent, window, cx)
    });
    let vcx = &mut VisualTestContext::from_window(window.into(), cx);
    let url = format!("http://127.0.0.1:{port}/");
    let tab = state.update(vcx, |s, cx| s.open_new_browser_tab(Some(url), cx).unwrap());
    wait_for(vcx, "the page", |vcx| {
        state.read_with(vcx, |s, _| {
            let title = s.browser_tab_meta(tab).unwrap().title.as_deref();
            title == Some("Page")
        })
    });
    state.update(vcx, |s, cx| {
        s.close_right_pane_tab(RightPaneLens::Browser(tab), cx);
    });
    wait_for(vcx, "Chromium is gone", |_| {
        !shared_host_is_alive_or_launching()
    });

    state.update(vcx, |s, cx| {
        s.set_right_pane(true, true, cx);
        s.set_window_mode(WorkbenchWindowMode::Editor, cx);
    });
    let restarted = WorkbenchState::new(runtime);
    assert_eq!(restarted.window_mode, WorkbenchWindowMode::Editor);
    assert!(restarted.right_pane_open && restarted.right_pane_expanded);
}

fn keep_alive(app: &str, url: &str, project: Option<&str>) -> KeepAliveRule {
    KeepAliveRule {
        app_id: app.into(),
        normalized_url: url.into(),
        allowed_origin: origin_of_url(url).unwrap(),
        project_id: project.map(str::to_owned),
        bound_tab_id: None,
    }
}

#[test]
fn at_most_two_pinned_apps_stay_alive_in_their_own_tabs() {
    let policy = BrowserLifecyclePolicy::default();
    let mut tabs = BrowserTabLifecycle::new(policy);
    let start = Instant::now();
    for id in 1..=4 {
        tabs.register(id, BrowserTabState::Unloaded);
        tabs.set_visible_tab(Some(id), start);
        tabs.mark_awake(id, start);
    }
    tabs.apply_keep_alive_rules(
        1,
        vec![
            keep_alive("a", "https://a.test/home", Some("one")),
            keep_alive("b", "https://b.test/", None),
            keep_alive("c", "https://c.test/", None),
        ],
    );
    let alive = |tabs: &BrowserTabLifecycle| [1, 2, 3, 4].map(|id| tabs.is_keep_alive(id));
    let (a, b, c) = ("https://a.test", "https://b.test", "https://c.test");
    tabs.resolve_keep_alive_tabs(&[
        (1, Some("one"), Some("https://a.test/home"), Some(a)),
        (2, Some("two"), Some("https://b.test/"), Some(b)),
        (3, Some("one"), Some("https://a.test/other"), Some(a)),
        (4, Some("two"), Some("https://c.test/"), Some(c)),
    ]);
    assert_eq!(alive(&tabs), [true, true, false, false]);
    tabs.resolve_keep_alive_tabs(&[
        (3, Some("one"), Some("https://a.test/other"), Some(a)),
        (1, Some("one"), Some("https://a.test/issue/9"), Some(a)),
        (2, Some("two"), Some("https://b.test/sub"), Some(b)),
    ]);
    assert_eq!(alive(&tabs), [true, true, false, false], "other pages");

    tabs.set_visible_tab(None, start);
    let hidden = start + Duration::from_secs(3);
    tabs.tick(hidden, 0);
    tabs.tick(hidden + policy.unload_after_frozen, 0);
    assert_eq!(tabs.state(1), BrowserTabState::Frozen);
    assert_eq!(tabs.state(2), BrowserTabState::Frozen);
    let later = start + Duration::from_secs(5000);
    let evicted = tabs.tick(later, policy.max_memory_bytes + 1);
    assert_eq!(evicted, [LifecycleAction::Unload(1)], "memory wins");

    let mut tabs = BrowserTabLifecycle::new(policy);
    tabs.register(1, BrowserTabState::Unloaded);
    tabs.register(2, BrowserTabState::Unloaded);
    tabs.apply_keep_alive_rules(1, vec![keep_alive("a", "https://a.test/home", None)]);
    let open = [
        (1, None, Some("https://a.test/home"), Some(a)),
        (2, None, Some("https://a.test/sub"), Some(a)),
    ];
    tabs.resolve_keep_alive_tabs_with_pinned(&open, &[(2, "a")]);
    assert!(!tabs.is_keep_alive(1) && tabs.is_keep_alive(2));
}

#[gpui::test]
fn a_pinned_app_keeps_one_tab_through_sign_in_and_a_restart(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let folder = TestTempDir::new("sage-pinned-app");
    let runtime = BackendRuntime::open_in(folder.to_owned()).unwrap();
    let apps = runtime
        .add_pinned_app("Docs", "http://127.0.0.1:41234/", None)
        .unwrap()
        .1;
    let app = &apps[0];
    assert_eq!(app.scope, PinnedAppScope::Global);
    let is_pinned = |state: &WorkbenchState, tab| {
        let tab = state.browser_tab_meta(tab).unwrap();
        let url = tab.url.as_deref().unwrap();
        match_pinned_app(&apps, tab.pinned_app_id.as_deref(), url).is_some()
    };
    let state = cx.new(|_| state_in_project(&runtime, "one"));
    let tab = state.update(cx, |s, cx| {
        let mut open = |s: &mut WorkbenchState| {
            s.open_or_focus_pinned_app(app.id.clone(), app.url.clone(), cx)
                .unwrap()
        };
        let tab = open(s);
        assert!(is_pinned(s, tab));
        assert_eq!(open(s), tab);
        for (url, pinned) in [
            ("http://127.0.0.1:41234/dashboard#sec", true),
            ("https://login.example.com/sso", false),
            ("http://127.0.0.1:41234/home", true),
        ] {
            let patch = BrowserTabMetaPatch {
                url: Some(url.into()),
                ..BrowserTabMetaPatch::default()
            };
            s.apply_browser_tab_patch(tab, patch, cx);
            assert_eq!(is_pinned(s, tab), pinned, "{url}");
        }
        s.flush_browser_tab_persistence();
        tab
    });

    let restarted = cx.new(|_| state_in_project(&runtime, "one"));
    restarted.update(cx, |s, cx| {
        assert!(is_pinned(s, tab));
        let opened = s.open_or_focus_pinned_app(app.id.clone(), app.url.clone(), cx);
        assert_eq!(opened, Some(tab));
        s.set_right_pane(true, false, cx);
        s.sidebar_collapsed = true;
        s.right_pane_lens = RightPaneLens::Changes;
    });
    let window = cx.add_window(|window, cx| {
        let terminal = cx.new(|cx| TerminalDock::new(restarted.clone(), window, cx));
        let agent = cx.new(|cx| AgentView::new(restarted.clone(), terminal, window, cx));
        Root::new(agent, window, cx)
    });
    let vcx = &mut VisualTestContext::from_window(window.into(), cx);
    draw(vcx);
    draw(vcx);
    let part = |tab: u64, part: &str| &*format!("rp-tab-browser-{tab}{part}").leak();
    let sounds = |url: Option<&str>| BrowserTabMetaPatch {
        url: url.map(Into::into),
        audible: Some(true),
        ..BrowserTabMetaPatch::default()
    };
    restarted.update(vcx, |s, cx| {
        s.apply_browser_tab_patch(tab, sounds(None), cx)
    });
    let buttons_are_apart = |vcx: &mut VisualTestContext, tab: u64| {
        draw(vcx);
        let pill = vcx.debug_bounds(part(tab, "")).unwrap();
        let [mute, pin, close] =
            ["-audio", "-pin", "-x"].map(|name| vcx.debug_bounds(part(tab, name)).expect(name));
        assert!(!mute.intersects(&pin) && !pin.intersects(&close) && !mute.intersects(&close));
        assert!(close.right() <= pill.right());
    };
    buttons_are_apart(vcx, tab);
    click(vcx, part(tab, "-audio"));
    restarted.read_with(vcx, |s, _| {
        assert!(s.browser_tab_meta(tab).is_some_and(|tab| tab.muted));
    });
    click(vcx, part(tab, "-pin"));
    assert!(!shared_host_is_alive_or_launching());
    assert!(runtime.pinned_apps(None).unwrap().1.is_empty());
    restarted.read_with(vcx, |s, _| {
        assert_eq!(s.browser_tab_meta(tab).unwrap().pinned_app_id, None);
    });
    buttons_are_apart(vcx, tab);

    let blank = restarted.update(vcx, |s, cx| {
        for _ in 0..10 {
            s.open_new_browser_tab(None, cx);
        }
        s.open_new_browser_tab(None, cx).unwrap()
    });
    draw(vcx);
    restarted.update(vcx, |s, cx| {
        s.apply_browser_tab_patch(blank, sounds(Some("https://sound.example/")), cx);
    });
    draw(vcx);
    buttons_are_apart(vcx, blank);
    let strip = vcx.debug_bounds("rp-tab-strip-scroll").unwrap();
    let close = vcx.debug_bounds(part(blank, "-x")).unwrap();
    assert!(close.right() <= strip.right(), "the active tab is in view");
}

#[gpui::test]
fn two_windows_pin_and_unpin_one_app_without_a_double(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let folder = TestTempDir::new("sage-pin-race");
    let runtime = BackendRuntime::open_in(folder.to_owned()).unwrap();
    let toggle = || runtime.toggle_pinned_app("Docs", "https://docs.rs/guide", Some("one"));
    let count = || runtime.pinned_apps(Some("one")).unwrap().1.len();
    std::thread::scope(|scope| {
        let both = [scope.spawn(toggle), scope.spawn(toggle)];
        for thread in both {
            thread.join().unwrap().unwrap();
        }
    });
    assert_eq!(count(), 0);
    toggle().unwrap();
    assert_eq!(count(), 1);
}

#[gpui::test]
fn a_site_tab_shows_only_in_the_chat_it_was_opened_in(cx: &mut TestAppContext) {
    let root = TestTempDir::new("sage-tab-owner");
    let (repo, other_repo) = (root.join("repo"), root.join("other"));
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&other_repo).unwrap();
    let rt = BackendRuntime::open_in(root.join("profile")).unwrap();
    let other = rt.create_project(&other_repo).unwrap().project.unwrap().id;
    let project = rt.create_project(&repo).unwrap().project.unwrap().id;
    let [b, c, a] = [(); 3].map(|()| rt.create_chat(&project).unwrap());
    let url = "https://en.wikipedia.org/wiki/Edo";
    let app = rt.add_pinned_app("Edo", url, None).unwrap().1.remove(0);
    let from_older_version = sage_workbench_store::PersistedBrowserTab {
        id: 1,
        project_id: Some(project.clone()),
        chat_id: None,
        url: Some(url.into()),
        title: None,
        position: 0,
        is_active: false,
        pinned_app_id: Some(app.id.clone()),
    };
    rt.settings()
        .upsert_browser_tab(&from_older_version)
        .unwrap();
    let site = RightPaneLens::Browser(1);

    let st = cx.new(|_| WorkbenchState::new(rt.clone()));
    let in_b = st.update(cx, |s, cx| {
        assert_eq!(s.active_chat_id.as_ref(), Some(&a));
        assert_eq!(
            s.right_pane_tabs,
            [site],
            "an older tab goes to the open chat"
        );
        s.open_right_pane_lens(site, cx);

        s.select_chat(b.clone(), cx);
        assert!(s.right_pane_tabs.is_empty());
        assert_eq!(s.right_pane_lens, RightPaneLens::NewTab);
        let in_b = s
            .open_or_focus_pinned_app(app.id.clone(), app.url.clone(), cx)
            .unwrap();
        assert_ne!(
            in_b, 1,
            "opening the app here leaves the other chat's tab there"
        );
        let popup = s.open_browser_tab_after(Some(1), Some("https://a.test/".into()), cx);
        assert_eq!(s.right_pane_tabs, [RightPaneLens::Browser(in_b)]);
        s.close_right_pane_tab(RightPaneLens::Browser(popup.unwrap()), cx);
        assert_eq!(s.right_pane_lens, RightPaneLens::Browser(in_b));

        s.select_chat(a.clone(), cx);
        assert_eq!(
            (&s.right_pane_tabs[..], s.right_pane_lens),
            (&[site][..], site)
        );

        s.open_right_pane_lens(RightPaneLens::Terminal, cx);
        s.select_chat(b.clone(), cx);
        s.select_chat(a.clone(), cx);
        assert_eq!(s.right_pane_tabs, [site, RightPaneLens::Terminal]);
        assert_eq!(s.right_pane_lens, RightPaneLens::Terminal);
        s.close_right_pane_tab(RightPaneLens::Terminal, cx);

        s.open_chat_to_side(c.clone(), cx);
        s.focus_visible_chat(c.clone(), cx);
        s.open_right_pane_lens(RightPaneLens::Changes, cx);
        s.close_split_slot(&c, cx);
        assert_eq!(
            s.right_pane_tabs,
            [site],
            "closing a side shows the other chat's tabs"
        );
        s.select_chat(b.clone(), cx);
        s.flush_browser_tab_persistence();
        in_b
    });

    let st = cx.new(|_| WorkbenchState::new(rt.clone()));
    st.update(cx, |s, cx| {
        assert_eq!(s.active_chat_id.as_ref(), Some(&b));
        assert_eq!(s.right_pane_lens, RightPaneLens::Browser(in_b));
        s.select_chat(a.clone(), cx);
        assert_eq!(
            (&s.right_pane_tabs[..], s.right_pane_lens),
            (&[site][..], site)
        );
        s.move_thread(&project, &other, "other", &a, cx);
    });
    cx.run_until_parked();
    st.update(cx, |s, cx| {
        assert!(s.select_chat_in_project(&other, a.clone(), cx));
        assert_eq!(s.right_pane_tabs, [site], "a moved chat keeps its tabs");
        s.purge_chat_ephemeral_state(&a, cx);
        s.flush_browser_tab_persistence();
    });
    let saved = rt.settings().load_browser_tabs().unwrap();
    assert_eq!(saved.iter().map(|t| t.id).collect::<Vec<_>>(), [in_b]);
}

#[test]
fn page_pictures_are_bounded_and_never_kept_for_sign_in_pages() {
    let folder = TestTempDir::new("sage-page-pictures");
    let mut cache = BrowserSnapshotCache::new(Some(folder.to_owned()));
    for (url, bytes, kept) in [
        ("https://accounts.google.com/signin", 1024, false),
        ("https://login.microsoftonline.com/oauth", 1024, false),
        ("https://corp.okta.com/app", 1024, false),
        ("https://1password.com/vault", 1024, false),
        ("file:///etc/passwd", 1024, false),
        ("https://ok.test/app", 0, false),
        ("https://ok.test/app", MAX_SNAPSHOT_JPEG_BYTES + 1, false),
        ("https://ok.test/app", 1024, true),
    ] {
        let put = cache.put(SnapshotKey::Tab(1), snapshot(url, vec![0xAB; bytes]));
        assert_eq!(put, kept, "{url} {bytes}");
    }
    for id in 0..12 {
        let picture = snapshot("https://many.test/", vec![0xAB; 240 * 1024]);
        assert!(cache.put(SnapshotKey::Tab(id), picture));
        assert!(cache.ram_len() <= MAX_RAM_ENTRIES && cache.ram_bytes() <= MAX_RAM_BYTES);
    }
    let pixels = vec![0x77; 1800 * 1200 * 4];
    let jpeg = encode_bgra_snapshot_jpeg(&pixels, 1800, 1200, 1024, MAX_SNAPSHOT_JPEG_BYTES);
    assert!(jpeg.unwrap().len() <= MAX_SNAPSHOT_JPEG_BYTES);

    cache.clear_all();
    let home = snapshot("https://docs.test/home", small_jpeg());
    let key = SnapshotKey::PinnedApp("docs".into());
    assert!(cache.put(key.clone(), home.clone()));
    assert!(cache.write_pinned_to_disk("docs", &home));
    let mut finds = |url, dark| cache.lookup(&key, url, dark).is_some();
    assert!(finds("https://docs.test/sub", true));
    assert!(!finds("https://docs.test/sub", false), "other theme");
    assert!(!finds("https://evil.test/", true), "other site");
    let mut restarted = BrowserSnapshotCache::new(Some(folder.to_owned()));
    let found = restarted.lookup(&key, "https://docs.test/", true);
    assert!(found.is_some());
    for n in 0..20 {
        assert!(restarted.write_pinned_to_disk(&format!("app-{n}"), &home));
    }
    assert!(restarted.disk_stats().0 <= MAX_DISK_FILES);
    restarted.clear_all();
    assert_eq!((restarted.ram_len(), restarted.disk_stats().0), (0, 0));
}

#[test]
fn clearing_a_site_removes_its_pictures_and_stops_a_late_one() {
    let folder = TestTempDir::new("sage-cleared-pictures");
    let pictures = folder.join("browser-snapshots");
    let picture = snapshot("https://cold.test/app", small_jpeg());
    let write = |generation| write_pinned_to_disk_checked(&pictures, "app", &picture, generation);
    let stored = || {
        BrowserSnapshotCache::new(Some(pictures.clone()))
            .disk_stats()
            .0
    };
    assert!(write(None));
    assert_eq!(stored(), 1);
    let before = snapshot_clear_generation();
    scrub_origin_snapshots("https://cold.test", Some(&folder.join("browser-profile")));
    assert_eq!(stored(), 0);
    assert!(!write(Some(before)));
    assert_eq!(stored(), 0);
}

#[gpui::test]
fn a_frozen_page_shows_its_picture_and_hovering_a_pin_starts_no_browser(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let folder = TestTempDir::new("sage-frozen-pinned-app");
    let runtime = BackendRuntime::open_in(folder.to_owned()).unwrap();
    let home = "https://app.test/home";
    let apps = runtime.add_pinned_app("App", home, None).unwrap().1;
    let state = cx.new(|_| {
        let mut state = state_in_project(&runtime, "one");
        state.theme = UiTheme::Dark;
        state.browser_tabs.push(BrowserTabMeta {
            id: 1,
            url: Some(home.into()),
            pinned_app_id: Some(apps[0].id.clone()),
            ..BrowserTabMeta::default()
        });
        state
    });
    let (pane, mut page) = open_pane(cx, &state, 1);
    let vcx = &mut page;
    pane.update(vcx, |pane, cx| {
        pane.test_install_live_frame(home, &small_jpeg(), cx);
        pane.set_frozen(true, cx);
    });
    draw(vcx);
    assert!(!pane.read_with(vcx, |pane, _| pane.has_last_live_frame()));
    pane.update(vcx, |pane, cx| pane.set_frozen(false, cx));
    draw(vcx);
    assert!(shown(vcx, "browser-snapshot-loading"));
    let title = pane.read_with(vcx, |pane, _| pane.tab_title());
    assert_eq!(
        title, None,
        "the tab keeps the title it had, not the address"
    );
    state.update(vcx, |state, cx| {
        state.theme = UiTheme::Light;
        cx.notify();
    });
    draw(vcx);
    draw(vcx);
    let stale = pane.read_with(vcx, |pane, _| pane.is_surface_snapshot());
    assert!(!stale, "a dark picture in the light theme");
    pane.update(vcx, |pane, cx| {
        let sign_in = "https://accounts.google.com/signin";
        pane.test_install_live_frame(sign_in, &small_jpeg(), cx);
        pane.set_frozen(true, cx);
    });
    draw(vcx);
    assert!(pane.read_with(vcx, |pane, _| pane.has_last_live_frame()));
    close_window(vcx);

    let window = cx.add_window(|window, cx| WorkbenchView::new(state.clone(), window, cx));
    let vcx = &mut VisualTestContext::from_window(window.into(), cx);
    state.update(vcx, |state, cx| {
        state.surface_prefs.show_labels = true;
        state.set_window_mode(WorkbenchWindowMode::Surface, cx);
    });
    draw(vcx);
    draw(vcx);
    let pin = vcx.debug_bounds(format!("surface-rail-pin-{}", apps[0].id).leak());
    vcx.simulate_mouse_move(pin.unwrap().center(), None, Modifiers::none());
    vcx.executor().advance_clock(Duration::from_millis(600));
    draw(vcx);
    state.read_with(vcx, |state, _| {
        assert!(state.hovered_rail_pinned_app.is_some());
        let tab = state.browser_tab_meta(1).unwrap();
        assert_eq!(tab.lifecycle_state, BrowserTabState::Unloaded);
    });
    assert!(!shared_host_is_alive_or_launching());
}

#[gpui::test]
fn an_unreadable_pin_database_is_reported_once(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let folder = TestTempDir::new("sage-broken-pins");
    fs::create_dir(folder.join(PINNED_APPS_FILE_NAME)).unwrap();
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (_pane, vcx) = &mut open_pane(cx, &state, 1);
    let told = |vcx: &VisualTestContext| state.read_with(vcx, |state, _| state.toasts.len());
    wait_for(vcx, "the notice", |vcx| told(vcx) > 0);
    for _ in 0..8 {
        draw(vcx);
    }
    assert_eq!(told(vcx), 1);

    let (_next, vcx) = &mut open_pane(cx, &state, 2);
    for _ in 0..8 {
        draw(vcx);
    }
    assert_eq!(told(vcx), 1, "another tab says it again");
}
