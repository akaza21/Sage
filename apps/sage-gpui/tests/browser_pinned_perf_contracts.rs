//! Black-box contracts for PINNED-BROWSER-PERF-1 (`T1.3`, `T1.4`, `T2.1`, R2 `PBP-1..PBP-9`).

use std::{fs, io::*, net::*, thread::sleep, time::*};

use gpui::{AppContext as _, TestAppContext, VisualTestContext, px, size};
use gpui_component::Root;
use sage_domain::chat::WorkbenchWindowMode as Mode;
use sage_gpui::browser::lifecycle::KeepAliveRule;
use sage_gpui::{agent::AgentView, browser::*, runtime::BackendRuntime, state::*, terminal::*};

static HOST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn wait(
    mut v: Option<&mut VisualTestContext>,
    s: u64,
    mut f: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let dl = Instant::now() + Duration::from_secs(s);
    while Instant::now() < dl {
        if let Some(vcx) = v.as_deref_mut() {
            vcx.run_until_parked();
            vcx.update(|w, cx| w.draw(cx).clear(cx));
            if f(vcx) {
                return;
            }
        } else if !shared_host_is_alive_or_launching() {
            return;
        }
        sleep(Duration::from_millis(20));
    }
    panic!("timed out");
}

#[gpui::test]
fn pinned_browser_perf_1_contracts(cx: &mut TestAppContext) {
    let _g = HOST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    wait(None, 10, |_| false);
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let srv = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/", srv.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut s in srv.incoming().take(64).flatten() {
            std::thread::spawn(move || {
                let mut b = [0u8; 4096];
                let Ok(n) = s.read(&mut b) else { return };
                let is_spa = b[..n].windows(4).any(|w| w == b"/spa");
                let h = if is_spa {
                    "<!doctype html><head><title>BOOT</title><script>history.replaceState(null,'','/spa#boot');document.addEventListener('DOMContentLoaded',()=>{document.title='SPA_DONE';});</script></head><body>SPA</body>".to_owned()
                } else {
                    "<!doctype html><title>OK</title><body>OK</body>".to_owned()
                };
                let r = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n{h}",
                    h.len()
                );
                let _ = (s.write_all(r.as_bytes()), s.shutdown(Shutdown::Write));
            });
        }
    });
    let root = std::env::temp_dir().join(format!("sage-perf-{}", uuid::Uuid::new_v4()));
    let mut good = String::new();
    for (c, want) in [
        ("cold", 1),
        ("hit", 0),
        ("bad", 1),
        ("old", 1),
        ("os", 1),
        ("dir", 1),
    ] {
        let dir = root.join(c);
        let cache = dir.join("browser-profile/.sage-client-identity.json");
        fs::create_dir_all(cache.parent().unwrap()).unwrap();
        match c {
            "hit" => fs::write(&cache, &good).unwrap(),
            "bad" => fs::write(&cache, "{bad").unwrap(),
            "old" => fs::write(&cache, good.replace("Chrome/", "Old/")).unwrap(),
            "os" => fs::write(
                &cache,
                good.replace("\"os_version\":\"", "\"os_version\":\"stale-"),
            )
            .unwrap(),
            "dir" => fs::create_dir_all(&cache).unwrap(),
            _ => {}
        }
        let rt = BackendRuntime::open_in(dir).unwrap();
        let st = cx.new(|_| WorkbenchState::new(rt.clone()));
        let (mut slot, mut vp, p0) = (None, None, BrowserPane::identity_live_probe_count());
        let win = cx.add_window(|w, cx| {
            let bp = cx.new(|cx| {
                let mut p = BrowserPane::new_for_tab(st.clone(), 1, w, cx);
                if c == "cold" {
                    p.seed_initial_viewport_bounds(700.0, 620.0, 1.0);
                }
                p.load_url(base.clone(), w, cx);
                vp = p.synced_desktop_viewport();
                p
            });
            slot = Some(bp.clone());
            Root::new(bp, w, cx)
        });
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        let bp = slot.unwrap();
        let is_t =
            |v: &VisualTestContext, w| bp.read_with(v, |b, _| b.tab_title().as_deref() == Some(w));
        wait(Some(&mut vcx), 20, |v| is_t(v, "OK"));
        assert_eq!(BrowserPane::identity_live_probe_count() - p0, want, "{c}");
        if c == "cold" {
            assert_eq!(vp, Some((700, 620)));
            good = fs::read_to_string(&cache).unwrap();
            // PBP-1: read-after-write via WorkbenchState::new and Drop durability (no manual flush).
            st.update(&mut vcx, |s, cx| {
                s.set_right_pane(true, false, cx);
                s.set_right_pane(true, true, cx);
                s.set_window_mode(Mode::Editor, cx);
            });
            let reopened = WorkbenchState::new(rt.clone());
            assert_eq!(
                (
                    reopened.window_mode,
                    reopened.right_pane_open,
                    reopened.right_pane_expanded
                ),
                (Mode::Editor, true, true)
            );
            drop(reopened);
            let l = rt.settings().workbench_layout().unwrap().unwrap();
            assert_eq!(
                (l.window_mode, l.agent_pane_open, l.agent_pane_maximized),
                (Mode::Editor, true, true)
            );
        } else if c == "dir" {
            assert!(cache.is_dir());
        } else if c == "hit" {
            // PBP-2: SPA boot replaceState before DOMContentLoaded must NOT end wait_for_ready early.
            let spa_url = format!("{base}spa");
            bp.update_in(&mut vcx, |b, w, cx| b.load_url(spa_url, w, cx));
            wait(Some(&mut vcx), 10, |v| is_t(v, "SPA_DONE"));
            let vis = |v: &mut VisualTestContext, on| {
                bp.update(v, |b, cx| (b.set_visible(on, cx), b.set_frozen(!on, cx)))
            };
            vis(&mut vcx, false);
            vcx.simulate_resize(size(px(540.0), px(700.0)));
            vcx.update(|w, cx| w.draw(cx).clear(cx));
            vcx.run_until_parked();
            sleep(Duration::from_millis(80));
            let caps = |v: &VisualTestContext| bp.read_with(v, |b, _| b.screenshot_capture_count());
            let (c0, sc0) = (caps(&vcx), BrowserPane::screencast_start_count());
            vis(&mut vcx, true);
            wait(Some(&mut vcx), 10, |v| caps(v) > c0);
            sleep(Duration::from_millis(150));
            vcx.run_until_parked();
            assert_eq!(
                (caps(&vcx) - c0, BrowserPane::screencast_start_count() - sc0),
                (1, 1)
            );
        }
        drop(bp);
        vcx.update(|w, _| w.remove_window());
        vcx.run_until_parked();
        drop(vcx);
        cx.run_until_parked();
        wait(None, 10, |_| false);
    }
    // PBP-3 / PBP-8: cross-project + global keep_alive resolution, sticky drift, cap of 2, and bounds.
    let pol = BrowserLifecyclePolicy::default();
    let (t0, sec) = (Instant::now(), Duration::from_secs);
    let mut lc = BrowserTabLifecycle::new(pol);
    for id in 1..=10 {
        lc.register(id, BrowserTabState::Unloaded);
        lc.set_visible_tab(Some(id), t0 + sec(id * 3));
        lc.mark_awake(id, t0 + sec(id * 3));
    }
    let (pa, pb) = (Some("pA"), Some("pB"));
    let (oa, og, oc) = ("https://a.test", "https://g.test", "https://c.test");
    let mk = |id: &str, u: &str, o: &str, p: Option<&str>| KeepAliveRule {
        app_id: id.into(),
        normalized_url: u.into(),
        allowed_origin: o.into(),
        project_id: p.map(str::to_owned),
        bound_tab_id: None,
    };
    lc.apply_keep_alive_rules(
        1,
        vec![
            mk("a1", "https://a.test/home", oa, pa),
            mk("g1", "https://g.test/", og, None),
            mk("over", "https://c.test/", oc, None),
        ],
    );
    let td = |id, p, u, o| (id, p, Some(u), Some(o));
    let ka = |l: &BrowserTabLifecycle| (1..=4).map(|i| l.is_keep_alive(i)).collect::<Vec<_>>();
    // Exact URL binds tab 1 (pA) & tab 2 (global); tab 3 is unrelated same-origin; tab 4 hits cap.
    lc.resolve_keep_alive_tabs(&[
        td(1, pa, "https://a.test/home", oa),
        td(2, pb, "https://g.test/", og),
        td(3, pa, "https://a.test/other", oa),
        td(4, pb, "https://c.test/", oc),
    ]);
    assert_eq!(ka(&lc), [true, true, false, false]);
    // Project switch + URL drift on tab 1 preserves sticky binding over unrelated same-origin tab 3.
    lc.resolve_keep_alive_tabs(&[
        td(3, pa, "https://a.test/other", oa),
        td(1, pa, "https://a.test/issue/9", oa),
        td(2, pb, "https://g.test/sub", og),
    ]);
    assert_eq!(ka(&lc), [true, true, false, false]);
    lc.set_visible_tab(None, t0 + sec(40));
    let _ = lc.tick(t0 + sec(43), 0);
    let _ = lc.tick(t0 + sec(43) + pol.unload_after_frozen, 0);
    use BrowserTabState::Frozen;
    let st12 = (lc.state(1), lc.state(2), lc.next_deadline());
    assert_eq!(st12, (Frozen, Frozen, None));
    let ev = lc.tick(t0 + sec(5000), pol.max_memory_bytes + 1);
    assert_eq!(ev, vec![LifecycleAction::Unload(1)]);
    // PBP-5 / PBP-9: cold AgentView mount_browser_tab seeds without root_bounds and closes to 0 orphans.
    let dir = root.join("agent");
    fs::create_dir_all(&dir).unwrap();
    let rt = BackendRuntime::open_in(dir).unwrap();
    let st = cx.new(|_| WorkbenchState::new(rt));
    let win = cx.add_window(|w, cx| {
        let t = cx.new(|cx| TerminalDock::new(st.clone(), w, cx));
        Root::new(cx.new(|cx| AgentView::new(st.clone(), t, w, cx)), w, cx)
    });
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    let tid = st.update(&mut vcx, |s, cx| {
        s.open_new_browser_tab(Some(base), cx).unwrap()
    });
    let loaded = |v: &mut VisualTestContext| {
        st.read_with(v, |s, _| {
            s.browser_tab_meta(tid)
                .is_some_and(|m| m.title.as_deref() == Some("OK"))
        })
    };
    wait(Some(&mut vcx), 20, loaded);
    st.update(&mut vcx, |s, cx| {
        s.close_right_pane_tab(RightPaneLens::Browser(tid), cx)
    });
    wait(Some(&mut vcx), 10, |_| !shared_host_is_alive_or_launching());
    vcx.update(|w, _| w.remove_window());
    vcx.run_until_parked();
    drop(vcx);
    cx.run_until_parked();
    let _ = fs::remove_dir_all(&root);
}
