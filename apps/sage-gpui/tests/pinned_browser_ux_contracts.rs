//! Black-box contracts for `PINNED-BROWSER-UX-2` (`A1`, `A2`, `A3`, `T1.1`, `T1.2`, `T1.5`):
//! 1. Rendered `AgentView`: no `hdr-new-chat` `+`, rail `X` unpin click isolation, persistent
//!    pin matching across redirects/chats/unloaded tabs, Global cross-project reuse, exact-ID unpin.
//! 2. `BrowserSnapshotCache`: `256 KiB` / `8` / `1.5 MiB` / `16` disk caps, `is_sensitive_origin`
//!    rejection, Dark/Light & origin invalidation, and RAM+disk scrubbing.
//! 3. `BrowserPane` freeze BGRA eviction + snapshot wake surface + `d2` hover pre-thaw guardrail
//!    (never wakes `Unloaded`) + `pinned_app_id` keep-alive priority.

use std::{fs, sync::Arc, time::*};

use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext};
use gpui_component::Root;
use sage_domain::project::ProjectSummary;
use sage_gpui::browser::lifecycle::KeepAliveRule;
use sage_gpui::{agent::AgentView, browser::*, runtime::BackendRuntime, state::*, terminal::*};
use sage_workbench_store::{PinnedAppScope, PinnedAppStore, UiTheme};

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
fn a1_a2_a3_b1_pinned_ux_and_cross_project_contracts(cx: &mut TestAppContext) {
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
    // A1 + A2: no hdr-new-chat `+`; rail X unpins exact row without opening any browser tab.
    assert!(vcx.debug_bounds("hdr-new-chat").is_none());
    assert!(bounds_of(&mut vcx, format!("rail-app-wrap-{}", app.id)).is_some());
    let unpin = bounds_of(&mut vcx, format!("rail-app-unpin-{}", app.id)).unwrap();
    vcx.simulate_click(unpin.center(), Modifiers::none());
    pump(&mut vcx);
    assert!(st.read_with(&vcx, |s, _| s.browser_tabs.is_empty()));
    assert!(rt.pinned_apps(None).unwrap().1.is_empty());

    // A3 + B1: redirect persistence, Global cross-project reuse, cross-origin clear, unloaded Pin click.
    let apps2 = rt
        .add_pinned_app("Docs", "http://127.0.0.1:41234/", None)
        .unwrap()
        .1;
    let app2 = apps2[0].clone();
    let st_ops = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.active_project = Some(proj("proj-a", "Project A"));
        s
    });
    let tid = st_ops
        .update(&mut vcx, |s, cx| {
            s.open_or_focus_pinned_app(app2.id.clone(), app2.url.clone(), app2.scope, cx)
        })
        .unwrap();
    st_ops.update(&mut vcx, |s, cx| {
        let p = |u: &str| BrowserTabMetaPatch {
            url: Some(u.into()),
            ..Default::default()
        };
        s.apply_browser_tab_patch(tid, p("http://127.0.0.1:41234/dashboard#sec"), cx);
        let m = s.browser_tab_meta(tid).unwrap();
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
            normalize_pin_url("http://127.0.0.1:41234/a#frag"),
            Some("http://127.0.0.1:41234/a".into())
        );
        assert_eq!(
            s.open_or_focus_pinned_app(app2.id.clone(), app2.url.clone(), app2.scope, cx),
            Some(tid)
        );
        s.active_project = Some(proj("proj-b", "Project B"));
        assert_eq!(
            s.open_or_focus_pinned_app(app2.id.clone(), app2.url.clone(), app2.scope, cx),
            Some(tid)
        );
        assert_eq!(
            (
                s.browser_tabs.len(),
                s.browser_tab_meta(tid).unwrap().project_id.as_deref()
            ),
            (1, Some("proj-b"))
        );
        s.apply_browser_tab_patch(tid, p("https://other.example/page"), cx);
        assert_eq!(s.browser_tab_meta(tid).unwrap().pinned_app_id, None);
    });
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

#[test]
fn b2_snapshot_cache_bounds_privacy_invalidation_and_scrub_contracts() {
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
    cache.clear_all();
    for i in 0..12u64 {
        assert!(cache.put(
            SnapshotKey::Tab(i),
            rec(&format!("https://t{i}.test/"), true, 240 * 1024, i as i64)
        ));
        assert!(cache.ram_len() <= MAX_RAM_ENTRIES && cache.ram_bytes() <= MAX_RAM_BYTES);
    }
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
    fresh.remove_origin("https://docs.test");
    assert!(fresh.lookup(&pk, "https://docs.test/", true).is_none());
    fresh.clear_all();
    assert_eq!((fresh.ram_len(), fresh.disk_stats().0), (0, 0));
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn b2_b3_frozen_eviction_wake_snapshot_and_hover_guardrail_contracts(cx: &mut TestAppContext) {
    let _g = HOST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    cx.update(gpui_component::init);
    let root = std::env::temp_dir().join(format!("sage-wake-{}", uuid::Uuid::new_v4()));
    let r = rec("https://app.test/home", true, TINY_JPEG.len(), 100);
    assert!(
        BrowserSnapshotCache::new(Some(root.join("browser-snapshots")))
            .write_pinned_to_disk("app-1", &r)
    );
    let rt = BackendRuntime::open_in(root.clone()).unwrap();
    let st = cx.new(|_| {
        let mut s = WorkbenchState::new(rt);
        s.theme = UiTheme::Dark;
        s.browser_tabs.push(BrowserTabMeta {
            id: 1,
            url: Some("https://app.test/home".into()),
            pinned_app_id: Some("app-1".into()),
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
    bp.update(&mut vcx, |b, cx| {
        b.restore_snapshot_for_wake(
            Some((Some("app-1".into()), "https://app.test/home".into())),
            cx,
        );
    });
    pump(&mut vcx);
    assert!(bp.read_with(&vcx, |b, _| b.is_surface_snapshot()));
    assert!(
        vcx.debug_bounds("browser-snapshot-loading").is_some()
            && !shared_host_is_alive_or_launching()
    );
    bp.update(&mut vcx, |b, cx| b.set_frozen(true, cx));
    pump(&mut vcx);
    assert!(bp.read_with(&vcx, |b, _| b.is_surface_frozen_evicted()
        && !b.has_last_live_frame()));
    bp.update(&mut vcx, |b, cx| b.set_frozen(false, cx));
    pump(&mut vcx);
    assert!(bp.read_with(&vcx, |b, _| b.is_surface_snapshot()));
    st.update(&mut vcx, |s, cx| {
        s.theme = UiTheme::Light;
        cx.notify();
    });
    pump(&mut vcx);
    assert!(!bp.read_with(&vcx, |b, _| b.is_surface_snapshot()));

    let (mut lc, t0) = (
        BrowserTabLifecycle::new(BrowserLifecyclePolicy::default()),
        Instant::now(),
    );
    lc.register(1, BrowserTabState::Unloaded);
    lc.register(2, BrowserTabState::Unloaded);
    assert_eq!(
        (lc.on_hover_rest(1), lc.state(1)),
        (None, BrowserTabState::Unloaded)
    );
    lc.set_visible_tab(Some(2), t0);
    lc.mark_awake(2, t0);
    lc.set_visible_tab(None, t0 + Duration::from_secs(1));
    assert_eq!(
        lc.tick(t0 + Duration::from_secs(4), 0),
        vec![LifecycleAction::Freeze(2)]
    );
    assert_eq!(lc.on_hover_rest(2), Some(LifecycleAction::PreThaw(2)));
    assert_eq!(lc.on_hover_leave(2), Some(LifecycleAction::Freeze(2)));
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
    vcx.update(|w, _| w.remove_window());
    vcx.run_until_parked();
    let _ = fs::remove_dir_all(&root);
}
