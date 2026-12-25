//! Black-box contracts for `PINNED-BROWSER-UX-2` (`A1`–`A3`, `T1.1`, `T1.2`, `T1.5`, R2 `F1`–`F8`):
//! 1. Rendered `AgentView`: no `hdr-new-chat`, SSO cross-origin
//!    recovery (`F8`), `pinned_app_id` SQLite restart persistence (`F2`), Global reuse, unloaded Pin click.
//! 2. `BrowserSnapshotCache` bounds, HiDPI BGRA->JPEG re-encode (`F1`), cold-session origin scrub
//!    and clear-generation write guard (`F5`).
//! 3. Live-frame freeze eviction & uncacheable non-eviction (`F1`), real rendered rail hover
//!    pre-warm + `Editor`-mode cleanup (`T1.5`/`F6`), and failing pinned-app DB non-looping (`F3`/`F4`).

use std::{fs, sync::Arc, time::*};

use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext};
use gpui_component::Root;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::project::ProjectSummary;
use sage_gpui::browser::lifecycle::KeepAliveRule;
use sage_gpui::shell::WorkbenchView;
use sage_gpui::{agent::AgentView, browser::*, runtime::BackendRuntime, state::*, terminal::*};
use sage_workbench_store::{
    PINNED_APPS_FILE_NAME, PinnedAppScope, PinnedAppStore, UiTheme, encode_bgra_snapshot_jpeg,
};

static HOST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[rustfmt::skip]
const TINY_JPEG: &[u8] = &[
    0xFF,0xD8,0xFF,0xE0,0x00,0x10,0x4A,0x46,0x49,0x46,0x00,0x01,0x01,0x01,0x00,0x48,0x00,0x48,0x00,0x00,
    0xFF,0xDB,0x00,0x43,0x00,0x03,0x02,0x02,0x02,0x02,0x02,0x03,0x02,0x02,0x02,0x03,0x03,0x03,0x03,0x04,
    0x06,0x04,0x04,0x04,0x04,0x04,0x08,0x06,0x06,0x05,0x06,0x09,0x08,0x0A,0x0A,0x09,0x08,0x09,0x09,0x0A,
    0x0C,0x0F,0x0C,0x0A,0x0B,0x0E,0x0B,0x09,0x09,0x0D,0x11,0x0D,0x0E,0x0F,0x10,0x10,0x11,0x10,0x0A,0x0C,
    0x12,0x13,0x12,0x10,0x13,0x0F,0x10,0x10,0x10,0xFF,0xC0,0x00,0x0B,0x08,0x00,0x01,0x00,0x01,0x01,0x01,
    0x11,0x00,0xFF,0xC4,0x00,0x14,0x00,0x01,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,
    0x00,0x00,0x00,0x09,0xFF,0xC4,0x00,0x14,0x10,0x01,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,
    0x00,0x00,0x00,0x00,0x00,0x00,0xFF,0xDA,0x00,0x08,0x01,0x01,0x00,0x00,0x3F,0x00,0xD2,0xCF,0x20,0xFF,0xD9,
];

fn proj(id: &str, name: &str) -> ProjectSummary {
    ProjectSummary {
        id: id.into(),
        name: name.into(),
        roots: Vec::new(),
        is_internal: false,
    }
}

fn rec(url: &str, dark_mode: bool, bytes: usize, ts: i64) -> SnapshotRecord {
    let jpeg = if bytes == TINY_JPEG.len() {
        TINY_JPEG.to_vec()
    } else {
        vec![0xAB; bytes]
    };
    SnapshotRecord {
        jpeg: Arc::from(jpeg),
        url: url.into(),
        origin: origin_of_url(url).unwrap_or_default(),
        dark_mode,
        viewport_width: 800,
        viewport_height: 600,
        draw_width: 800.0,
        draw_height: 600.0,
        edge_bg: None,
        updated_at_ms: ts,
    }
}

fn bounds_of(vcx: &mut VisualTestContext, sel: String) -> Option<gpui::Bounds<gpui::Pixels>> {
    vcx.debug_bounds(Box::leak(sel.into_boxed_str()))
}

fn pump(vcx: &mut VisualTestContext) {
    for _ in 0..2 {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    }
}

#[gpui::test]
fn a1_a2_a3_b1_f2_f8_pinned_ux_restart_and_sso_contracts(cx: &mut TestAppContext) {
    let _g = HOST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    cx.update(gpui_component::init);
    let root = std::env::temp_dir().join(format!("sage-ux2-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    let rt = BackendRuntime::open_in(root.clone()).unwrap();
    let rev0 = PinnedAppStore::current_rev();
    let app = rt
        .add_pinned_app("Local App", "http://127.0.0.1:41234/", None)
        .unwrap()
        .1[0]
        .clone();
    assert!(PinnedAppStore::current_rev() > rev0 && app.scope == PinnedAppScope::Global);

    let st = cx.new(|_| WorkbenchState::new(rt.clone()));
    st.update(cx, |s, _| s.window_mode = WorkbenchWindowMode::Agent);
    let win = cx.add_window(|w, cx| {
        let t = cx.new(|cx| TerminalDock::new(st.clone(), w, cx));
        Root::new(cx.new(|cx| AgentView::new(st.clone(), t, w, cx)), w, cx)
    });
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    st.update(&mut vcx, |s, cx| {
        s.sidebar_collapsed = true;
        s.active_project = Some(proj("proj-a", "Project A"));
        s.pinned_apps_rev = s.pinned_apps_rev.wrapping_add(1);
        cx.notify();
    });
    pump(&mut vcx);
    // A1: no hdr-new-chat.
    assert!(vcx.debug_bounds("hdr-new-chat").is_none());
    rt.delete_pinned_app(&app.id, None).unwrap();

    // A3 + T1.1 + F8 (SSO recovery) + F2 (restart persistence):
    let apps2 = rt
        .add_pinned_app("Docs", "http://127.0.0.1:41234/", None)
        .unwrap()
        .1;
    let app2 = apps2[0].clone();
    let st_ops = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.window_mode = WorkbenchWindowMode::Agent;
        s.active_project = Some(proj("proj-a", "Project A"));
        s
    });
    let tid = st_ops
        .update(&mut vcx, |s, cx| {
            s.open_or_focus_pinned_app(app2.id.clone(), app2.url.clone(), cx)
        })
        .unwrap();
    st_ops.update(&mut vcx, |s, cx| {
        let p = |u: &str| BrowserTabMetaPatch {
            url: Some(u.into()),
            ..Default::default()
        };
        s.apply_browser_tab_patch(tid, p("http://127.0.0.1:41234/dashboard#sec"), cx);
        let m = s.browser_tab_meta(tid).unwrap();
        assert_eq!(
            match_pinned_app(
                &apps2,
                m.pinned_app_id.as_deref(),
                m.url.as_deref().unwrap()
            )
            .map(|a| a.id.as_str()),
            Some(app2.id.as_str())
        );
        // F8: SSO off-origin hop drops blue Pin while off-origin, then recovers on return.
        s.apply_browser_tab_patch(tid, p("https://login.example.com/sso"), cx);
        let m_sso = s.browser_tab_meta(tid).unwrap();
        assert!(
            match_pinned_app(
                &apps2,
                m_sso.pinned_app_id.as_deref(),
                "https://login.example.com/sso"
            )
            .is_none()
        );
        s.apply_browser_tab_patch(tid, p("http://127.0.0.1:41234/home"), cx);
        let m_back = s.browser_tab_meta(tid).unwrap();
        assert_eq!(
            match_pinned_app(
                &apps2,
                m_back.pinned_app_id.as_deref(),
                m_back.url.as_deref().unwrap()
            )
            .map(|a| a.id.as_str()),
            Some(app2.id.as_str())
        );
        assert_eq!(
            s.open_or_focus_pinned_app(app2.id.clone(), app2.url.clone(), cx),
            Some(tid)
        );
        s.flush_browser_tab_persistence();
    });
    // F2: fresh WorkbenchState after restart preserves pinned_app_id, blue Pin, and no-duplicate click.
    let st_reopen = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.window_mode = WorkbenchWindowMode::Agent;
        s.active_project = Some(proj("proj-a", "Project A"));
        s
    });
    st_reopen.update(&mut vcx, |s, cx| {
        let m = s
            .browser_tab_meta(tid)
            .expect("tab persisted across restart");
        assert_eq!(m.pinned_app_id.as_deref(), Some(app2.id.as_str()));
        assert_eq!(
            match_pinned_app(
                &apps2,
                m.pinned_app_id.as_deref(),
                m.url.as_deref().unwrap()
            )
            .map(|a| a.id.as_str()),
            Some(app2.id.as_str())
        );
        assert_eq!(
            s.open_or_focus_pinned_app(app2.id.clone(), app2.url.clone(), cx),
            Some(tid)
        );
        assert_eq!(s.browser_tabs.len(), 1);
    });
    // Rendered unloaded redirected tab Pin click unpins exact SQLite row without launching Chromium.
    let ui_tid = 77u64;
    st.update(&mut vcx, |s, cx| {
        s.browser_tabs.push(BrowserTabMeta {
            id: ui_tid,
            project_id: Some("proj-a".into()),
            url: Some("http://127.0.0.1:41234/dashboard#sec".into()),
            pinned_app_id: Some(app2.id.clone()),
            ..Default::default()
        });
        s.right_pane_tabs = vec![RightPaneLens::Changes, RightPaneLens::Browser(ui_tid)];
        s.right_pane_lens = RightPaneLens::Changes;
        s.right_pane_open = true;
        s.pinned_apps_rev = s.pinned_apps_rev.wrapping_add(1);
        cx.notify();
    });
    pump(&mut vcx);
    assert!(!shared_host_is_alive_or_launching());
    let pin = bounds_of(&mut vcx, format!("rp-tab-browser-{ui_tid}-pin")).unwrap();
    vcx.simulate_click(pin.center(), Modifiers::none());
    pump(&mut vcx);
    assert!(rt.pinned_apps(None).unwrap().1.is_empty());
    assert_eq!(
        st.read_with(&vcx, |s, _| s
            .browser_tab_meta(ui_tid)
            .unwrap()
            .pinned_app_id
            .clone()),
        None
    );
    vcx.update(|w, _| w.remove_window());
    vcx.run_until_parked();
    let _ = fs::remove_dir_all(&root);
}

#[gpui::test]
fn a_site_tab_shows_only_in_the_chat_it_was_opened_in(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("sage-tab-owner-{}", uuid::Uuid::new_v4()));
    let (repo, other_repo) = (root.join("repo"), root.join("other"));
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&other_repo).unwrap();
    let rt = BackendRuntime::open_in(root.join("profile")).unwrap();
    let other = rt.create_project(&other_repo).unwrap().project.unwrap().id;
    let project = rt.create_project(&repo).unwrap().project.unwrap().id;
    let [a, b, c] = [(); 3].map(|()| rt.create_chat(&project).unwrap());
    rt.persist_active_chat_id(&project, &a);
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
        s.open_right_pane_lens(RightPaneLens::Files, cx);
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
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn b2_f1_f5_snapshot_cache_hidpi_reencode_and_cold_scrub_contracts() {
    let dir = std::env::temp_dir().join(format!("sage-snap-{}", uuid::Uuid::new_v4()));
    let mut cache = BrowserSnapshotCache::new(Some(dir.clone()));
    for (url, bytes, ok) in [
        ("https://accounts.google.com/signin", 1024, false),
        ("https://login.microsoftonline.com/oauth", 1024, false),
        ("https://corp.okta.com/app", 1024, false),
        ("file:///etc/passwd", 1024, false),
        ("https://ok.test/app", 0, false),
        ("https://ok.test/app", MAX_SNAPSHOT_JPEG_BYTES + 1, false),
        ("https://ok.test/app", 1024, true),
    ] {
        assert_eq!(
            cache.put(SnapshotKey::Tab(1), rec(url, true, bytes, 1)),
            ok,
            "{url}"
        );
    }
    assert!(!is_cacheable_snapshot_url("https://1password.com/vault"));
    assert_eq!(
        normalize_pin_url("https://ok.test/a#frag"),
        Some("https://ok.test/a".into())
    );
    cache.clear_all();
    for i in 0..12u64 {
        assert!(cache.put(
            SnapshotKey::Tab(i),
            rec(&format!("https://t{i}.test/"), true, 240 * 1024, i as i64)
        ));
        assert!(cache.ram_len() <= MAX_RAM_ENTRIES && cache.ram_bytes() <= MAX_RAM_BYTES);
    }
    // F1: HiDPI 1800x1200 BGRA frame downscales/re-encodes strictly <= 256 KiB valid JPEG.
    let bgra = vec![0x77u8; 1800 * 1200 * 4];
    let fitted = encode_bgra_snapshot_jpeg(&bgra, 1800, 1200, 1024, MAX_SNAPSHOT_JPEG_BYTES)
        .expect("HiDPI BGRA must fit <= 256 KiB JPEG");
    assert!(fitted.len() <= MAX_SNAPSHOT_JPEG_BYTES && fitted.starts_with(&[0xFF, 0xD8]));

    // Theme/origin invalidation + disk reload + 16-file cap.
    cache.clear_all();
    let r = rec("https://docs.test/home", true, TINY_JPEG.len(), 10);
    let pk = SnapshotKey::PinnedApp("p1".into());
    assert!(cache.put(pk.clone(), r.clone()) && cache.write_pinned_to_disk("p1", &r));
    assert!(cache.lookup(&pk, "https://docs.test/sub", true).is_some());
    assert!(cache.lookup(&pk, "https://docs.test/sub", false).is_none());
    assert!(cache.lookup(&pk, "https://evil.test/", true).is_none());
    let mut fresh = BrowserSnapshotCache::new(Some(dir.clone()));
    assert!(fresh.lookup(&pk, "https://docs.test/", true).is_some());
    for i in 0..20usize {
        assert!(fresh.write_pinned_to_disk(
            &format!("app-{i}"),
            &rec(&format!("https://d{i}.test/"), true, 16 * 1024, i as i64)
        ));
    }
    assert!(fresh.disk_stats().0 <= MAX_DISK_FILES);
    fresh.clear_all();
    assert_eq!((fresh.ram_len(), fresh.disk_stats().0), (0, 0));

    // F5: cold-session origin scrub removes pre-existing disk files & blocks stale pre-clear writes.
    let cold_root = std::env::temp_dir().join(format!("sage-cold-{}", uuid::Uuid::new_v4()));
    let cold_snaps = cold_root.join("browser-snapshots");
    let cold_rec = rec("https://cold.test/app", true, TINY_JPEG.len(), 50);
    assert!(write_pinned_to_disk_checked(
        &cold_snaps,
        "cold-1",
        &cold_rec,
        None
    ));
    let pre_clear_gen = snapshot_clear_generation();
    scrub_origin_snapshots(
        "https://cold.test",
        Some(&cold_root.join("browser-profile")),
    );
    assert_eq!(
        BrowserSnapshotCache::new(Some(cold_snaps.clone()))
            .disk_stats()
            .0,
        0
    );
    assert!(!write_pinned_to_disk_checked(
        &cold_snaps,
        "cold-1",
        &cold_rec,
        Some(pre_clear_gen)
    ));
    assert_eq!(
        BrowserSnapshotCache::new(Some(cold_snaps)).disk_stats().0,
        0
    );
    let _ = (fs::remove_dir_all(&dir), fs::remove_dir_all(&cold_root));
}

#[gpui::test]
fn f1_f3_f4_f6_t15_live_eviction_hover_prewarm_and_retry_contracts(cx: &mut TestAppContext) {
    let _g = HOST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    cx.update(gpui_component::init);
    let root = std::env::temp_dir().join(format!("sage-f1f6-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    let rt = BackendRuntime::open_in(root.clone()).unwrap();
    let app = rt
        .add_pinned_app("App", "https://app.test/home", None)
        .unwrap()
        .1[0]
        .clone();
    let st = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.window_mode = WorkbenchWindowMode::Agent;
        s.theme = UiTheme::Dark;
        s.browser_tabs.push(BrowserTabMeta {
            id: 1,
            url: Some("https://app.test/home".into()),
            pinned_app_id: Some(app.id.clone()),
            ..Default::default()
        });
        s
    });
    let mut slot = None;
    let win = cx.add_window(|w, cx| {
        let bp = cx.new(|cx| BrowserPane::new_for_tab(st.clone(), 1, w, cx));
        slot = Some(bp.clone());
        Root::new(bp, w, cx)
    });
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    let bp = slot.unwrap();
    // F1: Live cacheable frame -> Freeze evicts BGRA & stashes JPEG -> Wake paints Snapshot.
    bp.update(&mut vcx, |b, cx| {
        b.test_install_live_frame("https://app.test/home", Some(TINY_JPEG.to_vec()), false, cx);
        b.set_frozen(true, cx);
    });
    pump(&mut vcx);
    assert!(bp.read_with(&vcx, |b, _| b.is_surface_frozen_evicted()
        && !b.has_last_live_frame()));
    bp.update(&mut vcx, |b, cx| b.set_frozen(false, cx));
    pump(&mut vcx);
    assert!(bp.read_with(&vcx, |b, _| b.is_surface_snapshot()));
    assert!(vcx.debug_bounds("browser-snapshot-loading").is_some());
    // Theme switch Dark -> Light drops stale Snapshot.
    st.update(&mut vcx, |s, cx| {
        s.theme = UiTheme::Light;
        cx.notify();
    });
    pump(&mut vcx);
    assert!(!bp.read_with(&vcx, |b, _| b.is_surface_snapshot()));
    // F1: Live uncacheable (sensitive) frame MUST NOT evict BGRA on freeze (zero blank flash).
    bp.update(&mut vcx, |b, cx| {
        b.test_install_live_frame("https://accounts.google.com/signin", None, false, cx);
        b.set_frozen(true, cx);
    });
    pump(&mut vcx);
    assert!(bp.read_with(&vcx, |b, _| !b.is_surface_frozen_evicted()
        && b.has_last_live_frame()));
    vcx.update(|w, _| w.remove_window());
    vcx.run_until_parked();

    // T1.5 + F6: hovering a pinned app in Surface never wakes Unloaded & cleans up on Editor switch.
    let win2 = cx.add_window(|w, cx| WorkbenchView::new(st.clone(), w, cx));
    let mut vcx2 = VisualTestContext::from_window(win2.into(), cx);
    st.update(&mut vcx2, |s, cx| {
        s.surface_prefs.show_labels = true;
        s.set_window_mode(WorkbenchWindowMode::Surface, cx);
        s.pinned_apps_rev = s.pinned_apps_rev.wrapping_add(1);
        cx.notify();
    });
    pump(&mut vcx2);
    let tile = bounds_of(&mut vcx2, format!("surface-rail-pin-{}", app.id)).unwrap();
    vcx2.simulate_mouse_move(tile.center(), None, Modifiers::none());
    vcx2.executor().advance_clock(Duration::from_millis(600));
    pump(&mut vcx2);
    assert_eq!(
        st.read_with(&vcx2, |s, _| s
            .hovered_rail_pinned_app
            .as_ref()
            .map(|h| h.app_id.clone())),
        Some(app.id.clone())
    );
    assert_eq!(
        st.read_with(&vcx2, |s, _| s.browser_tab_meta(1).unwrap().lifecycle_state),
        BrowserTabState::Unloaded
    );
    assert!(!shared_host_is_alive_or_launching());
    st.update(&mut vcx2, |s, cx| {
        s.window_mode = WorkbenchWindowMode::Editor;
        cx.notify();
    });
    pump(&mut vcx2);
    assert_eq!(
        st.read_with(&vcx2, |s, _| s.hovered_rail_pinned_app.clone()),
        None
    );
    vcx2.update(|w, _| w.remove_window());
    vcx2.run_until_parked();

    // F3 + F4: unopenable pinned-apps DB must not loop toasts or retries across renders.
    let bad_root = std::env::temp_dir().join(format!("sage-badpin-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(bad_root.join(PINNED_APPS_FILE_NAME)).unwrap();
    let bad_rt = BackendRuntime::open_in(bad_root.clone()).unwrap();
    let bad_st = cx.new(|_| WorkbenchState::new(bad_rt));
    let win3 = cx.add_window(|w, cx| {
        let bp = cx.new(|cx| BrowserPane::new_for_tab(bad_st.clone(), 1, w, cx));
        Root::new(bp, w, cx)
    });
    let mut vcx3 = VisualTestContext::from_window(win3.into(), cx);
    for _ in 0..4 {
        pump(&mut vcx3);
    }
    assert!(bad_st.read_with(&vcx3, |s, _| s.toasts.len() <= 1));
    vcx3.update(|w, _| w.remove_window());
    vcx3.run_until_parked();

    // Keep-alive pinned_app_id priority check.
    let mut lc = BrowserTabLifecycle::new(BrowserLifecyclePolicy::default());
    lc.register(1, BrowserTabState::Unloaded);
    lc.register(2, BrowserTabState::Unloaded);
    lc.apply_keep_alive_rules(
        1,
        vec![KeepAliveRule {
            app_id: "ka-1".into(),
            normalized_url: "https://ka.test/home".into(),
            allowed_origin: "https://ka.test".into(),
            project_id: None,
            bound_tab_id: None,
        }],
    );
    lc.resolve_keep_alive_tabs_with_pinned(
        &[
            (
                1,
                None,
                Some("https://ka.test/home"),
                Some("https://ka.test"),
            ),
            (
                2,
                None,
                Some("https://ka.test/sub"),
                Some("https://ka.test"),
            ),
        ],
        &[(2, "ka-1")],
    );
    assert_eq!((lc.is_keep_alive(1), lc.is_keep_alive(2)), (false, true));
    let _ = (fs::remove_dir_all(&root), fs::remove_dir_all(&bad_root));
}
