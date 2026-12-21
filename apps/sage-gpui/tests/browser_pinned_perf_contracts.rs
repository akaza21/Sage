//! Black-box contracts for PINNED-BROWSER-PERF-1 (`T1.3`, `T1.4`, `T2.1`).

use std::{fs, io::*, net::*, thread::sleep, time::*};

use gpui::{AppContext as _, TestAppContext, VisualTestContext, px, size};
use gpui_component::Root;
use sage_domain::chat::WorkbenchWindowMode as Mode;
use sage_gpui::{browser::*, runtime::BackendRuntime, state::WorkbenchState};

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
                let t = ["OK", "NEXT"][usize::from(b[..n].windows(5).any(|w| w == b"/next"))];
                let h = format!("<!doctype html><title>{t}</title><body>{t}</body>");
                let r = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{h}", h.len());
                let _ = (s.write_all(r.as_bytes()), s.shutdown(Shutdown::Write));
            });
        }
    });
    let root = std::env::temp_dir().join(format!("sage-perf-{}", uuid::Uuid::new_v4()));
    let mut good = String::new();
    for (c, want) in [("cold", 1), ("hit", 0), ("bad", 1), ("old", 1), ("dir", 1)] {
        let dir = root.join(c);
        let cache = dir.join("browser-profile/.sage-client-identity.json");
        fs::create_dir_all(cache.parent().unwrap()).unwrap();
        match c {
            "hit" => fs::write(&cache, &good).unwrap(),
            "bad" => fs::write(&cache, "{bad").unwrap(),
            "old" => fs::write(&cache, good.replace("Chrome/", "Old/")).unwrap(),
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
        let dp = BrowserPane::identity_live_probe_count() - p0;
        assert_eq!(dp, want, "{c}");
        if c == "cold" {
            assert_eq!(vp, Some((700, 620)));
            good = fs::read_to_string(&cache).unwrap();
            st.update(&mut vcx, |s, cx| {
                s.set_right_pane(true, false, cx);
                s.set_right_pane(true, true, cx);
                s.set_window_mode(Mode::Editor, cx);
                s.flush_layout_persistence();
            });
            let l = rt.settings().workbench_layout().unwrap().unwrap();
            let got = (l.window_mode, l.agent_pane_open, l.agent_pane_maximized);
            assert_eq!(got, (Mode::Editor, true, true));
        } else if c == "dir" {
            assert!(cache.is_dir());
        } else if c == "hit" {
            let (t0, next) = (Instant::now(), format!("{base}next"));
            bp.update_in(&mut vcx, |b, w, cx| b.load_url(next, w, cx));
            wait(Some(&mut vcx), 10, |v| is_t(v, "NEXT"));
            assert!(t0.elapsed() < Duration::from_secs(3));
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
    let pol = BrowserLifecyclePolicy::default();
    let (t0, sec) = (Instant::now(), Duration::from_secs);
    let mut lc = BrowserTabLifecycle::new(pol);
    for id in 1..=10 {
        lc.register(id, BrowserTabState::Unloaded);
        lc.set_visible_tab(Some(id), t0 + sec(id * 3));
        lc.mark_awake(id, t0 + sec(id * 3));
        lc.set_keep_alive(id, id <= 2);
    }
    lc.set_visible_tab(None, t0 + sec(40));
    let _ = (
        lc.tick(t0 + sec(43), 0),
        lc.tick(t0 + sec(43) + pol.unload_after_frozen, 0),
    );
    use BrowserTabState::{Frozen, Unloaded};
    assert_eq!(
        (lc.state(1), lc.state(2), lc.next_deadline()),
        (Frozen, Frozen, None)
    );
    assert_eq!(
        lc.tick(t0 + sec(5000), pol.max_memory_bytes + 1),
        vec![LifecycleAction::Unload(1)]
    );
    lc.remove(2);
    assert_eq!(lc.state(2), Unloaded);
    let _ = fs::remove_dir_all(&root);
}
