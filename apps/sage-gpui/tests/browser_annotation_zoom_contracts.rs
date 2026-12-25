//! Wave 51/52 Part A/B real-Chromium contract tests (`OO1` exact ±2px rect after 2nd scroll &
//! fresh scrolled pick, `NN3` badge click selects without adding mark, `W50-P2-2` page-initiated
//! nav + `replaceState` clears marks, `LL2` title-less JSON clears prior title in tab & history,
//! `OO3` & `W51-P2-1` zoom 150% pane fill + decoded capture/screencast pixel-width check).

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Modifiers, VisualTestContext};
use gpui_component::Root;
use sage_gpui::browser::BrowserPane;
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::state::WorkbenchState;

/// Both contracts drive a visible tab in the one process-wide shared Chromium host. Two
/// concurrently visible test tabs share its headless window, so each `Page.bringToFront`
/// backgrounds the other and stalls its compositor (never the case in the app, which shows one
/// visible standard tab). Hold this guard for the whole test.
static SHARED_HOST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn serial_shared_host() -> std::sync::MutexGuard<'static, ()> {
    let guard = SHARED_HOST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let deadline = Instant::now() + Duration::from_secs(10);
    while sage_gpui::browser::shared_host_is_alive_or_launching() {
        assert!(
            Instant::now() < deadline,
            "previous browser test leaked a live shared Chromium host"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    guard
}

/// Serves `route(path) -> (content type, body)` on loopback, one thread per connection: Chrome
/// preconnects sockets it may never use, and a serial `read` on one would stall every request.
fn serve_loopback(route: fn(&str) -> (&'static str, &'static str)) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut s in listener.incoming().take(64).flatten() {
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let Ok(n) = s.read(&mut buf) else { return };
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req.split_whitespace().nth(1).unwrap_or("/");
                let (ct, body) = route(path);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes());
            });
        }
    });
    addr
}

fn pump_frame(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
}

fn wait_for(
    vcx: &mut VisualTestContext,
    secs: u64,
    mut pred: impl FnMut(&mut VisualTestContext) -> bool,
) -> bool {
    let dl = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < dl {
        pump_frame(vcx);
        if pred(vcx) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

fn mount_browser_tab(
    cx: &mut gpui::TestAppContext,
    prefix: &str,
    tab_id: u64,
) -> (
    std::path::PathBuf,
    BackendRuntime,
    gpui::Entity<WorkbenchState>,
    VisualTestContext,
    gpui::Entity<BrowserPane>,
) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let dir = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let rt = BackendRuntime::open_in(dir.clone()).unwrap();
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let mut slot = None;
    let win = cx.add_window(|w, cx| {
        let bp = cx.new(|cx| BrowserPane::new_for_tab(state.clone(), tab_id, w, cx));
        slot = Some(bp.clone());
        Root::new(bp, w, cx)
    });
    (
        dir,
        rt,
        state,
        VisualTestContext::from_window(win.into(), cx),
        slot.unwrap(),
    )
}

/// Real-Chromium GPUI end-to-end contract test. Run outside the sandbox with:
/// `cargo test -p sage-gpui --test browser_annotation_zoom_contracts w51_part_a_live_chromium_oo1_double_scroll_oo3_zoom_nn3_badge_and_p2_2_nav_clear -- --nocapture`
#[gpui::test]
fn w51_part_a_live_chromium_oo1_double_scroll_oo3_zoom_nn3_badge_and_p2_2_nav_clear(
    cx: &mut gpui::TestAppContext,
) {
    let _serial = serial_shared_host();
    let (dir, rt, state, mut vcx, bp) = mount_browser_tab(cx, "sage-w51-a", 51);
    let addr = serve_loopback(|path| match path {
        "/nav-replace" => (
            "text/html",
            "<!doctype html><html><head><title>Replaced</title></head><body>\
                     <script>history.replaceState(null,'','/nav-replace#clean');</script>\
                     <h1>Done</h1></body></html>",
        ),
        "/raw-json" => ("application/json", r#"{"ok":true}"#),
        "/zoom-static" => (
            "text/html",
            "<!doctype html><html><head><title>ZoomStatic</title></head>\
                     <body style='margin:0;background:#fff;font-size:16px'>Static</body></html>",
        ),
        "/zoom-anim" => (
            "text/html",
            "<!doctype html><html><head><title>ZoomAnim</title></head>\
                     <body style='margin:0;background:#fff;font-size:16px'>\
                     <div id='c'>0</div>\
                     <script>let n=0;setInterval(()=>{n++;document.getElementById('c').textContent=String(n);},80);</script>\
                     </body></html>",
        ),
        _ => (
            "text/html",
            "<!doctype html><html style='scroll-behavior:smooth'><head><title>SY:0</title></head>\
                     <body style='margin:0;height:2400px;background:#fff'>\
                     <button id='go' onclick=\"document.title='ARMED';setTimeout(()=>location='/nav-replace',3000)\" \
                      style='position:fixed;top:0;left:0;width:36px;height:36px;border:0;background:#eee'>go</button>\
                     <div style='height:200px'></div>\
                     <div id='a' style='margin-left:60px;width:240px;height:40px;background:#ddd'>Alpha Link</div>\
                     <div style='height:180px'></div>\
                     <div id='b' style='margin-left:60px;width:240px;height:40px;background:#ccc'>Beta Link</div>\
                     <div style='position:fixed;bottom:0;left:0;right:0;height:150px;background:#2244aa'>BottomBand</div>\
                     <script>window.addEventListener('scroll',()=>{document.title='SY:'+Math.round(window.scrollY);});</script>\
                     </body></html>",
        ),
    });
    let pump = pump_frame;
    let read_scroll_y = |vcx: &VisualTestContext| -> Option<f32> {
        bp.read_with(vcx, |b, _| {
            b.tab_title()
                .and_then(|t| t.strip_prefix("SY:").and_then(|n| n.parse::<f32>().ok()))
        })
    };

    bp.update_in(&mut vcx, |b, w, cx| {
        b.load_url(format!("http://{addr}/scroll"), w, cx);
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        pump(&mut vcx);
        if vcx.debug_bounds("browser-live-img").is_some() && read_scroll_y(&vcx) == Some(0.0) {
            break;
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    let frame_b = vcx.debug_bounds("browser-live-frame").unwrap_or_else(|| {
        panic!(
            "live frame mounted (url={:?} title={:?} toasts={:?})",
            bp.read_with(&vcx, |b, _| b.current_url().map(str::to_owned)),
            bp.read_with(&vcx, |b, _| b.tab_title()),
            state.read_with(&vcx, |s, _| s
                .toasts
                .iter()
                .map(|t| t.message.clone())
                .collect::<Vec<_>>())
        )
    });
    let frame_y = f32::from(frame_b.origin.y);
    assert_eq!(
        bp.read_with(&vcx, |b, _| b.tab_title()).as_deref(),
        Some("SY:0"),
        "W55 Live P1: titled page must display its <title> on the tab, not host/URL"
    );

    // Enter annotation mode and pick #a (doc y = 200) at scroll 0.
    let pill = vcx
        .debug_bounds("browser-comment-toggle")
        .expect("Ask pill")
        .center();
    vcx.simulate_click(pill, Modifiers::none());
    pump(&mut vcx);
    let pt_a = gpui::point(
        frame_b.origin.x + gpui::px(120.0),
        frame_b.origin.y + gpui::px(220.0),
    );
    vcx.simulate_mouse_down(pt_a, gpui::MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(pt_a, gpui::MouseButton::Left, Modifiers::none());
    let pick_dl = Instant::now() + Duration::from_secs(8);
    while Instant::now() < pick_dl && vcx.debug_bounds("browser-annotation-mark-1").is_none() {
        pump(&mut vcx);
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(vcx.debug_bounds("browser-annotation-mark-1").is_some());

    // W53-P2-2: verify the painted frame is full-height (bottom 150px band is painted #2244aa,
    // not clipped blank white/black at the initial 720px window height).
    {
        let img = bp
            .read_with(&vcx, |b, _| b.preview_thumbnail())
            .expect("W53-P2-2: live frame present");
        let sz = img.size(0);
        let (w, h) = (usize::from(sz.width), usize::from(sz.height));
        let bgra = img.as_bytes(0).expect("W53-P2-2: BGRA pixels");
        let row_y = h.saturating_sub(24);
        let blue_px = (0..w)
            .filter(|&x| {
                let o = (row_y * w + x) * 4;
                bgra[o] > 120 && bgra[o + 2] < 80
            })
            .count();
        assert!(
            blue_px > w / 2,
            "W53-P2-2: bottom 150px band must be painted, not clipped blank (blue_px={blue_px}, w={w}, h={h})"
        );
    }

    // OO1 + W54/W55 wheel burst (W53-P2-1, W54-P3-10): send a 5-tick wheel burst, verify the
    // painted frame moves mark 1 within <= 200 ms of the final tick with NO further input, and
    // verify dynamic document.title (SY:<scrollY>) AND mark 1's drawn Y match within ±2 px.
    for _ in 0..5 {
        vcx.simulate_event(gpui::ScrollEvent {
            position: frame_b.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-32.0))),
            modifiers: Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            ..Default::default()
        });
        pump(&mut vcx);
        std::thread::sleep(Duration::from_millis(25));
    }
    let burst_end = Instant::now();
    let mut painted_at = None;
    let burst_dl = Instant::now() + Duration::from_secs(3);
    while Instant::now() < burst_dl {
        pump(&mut vcx);
        if painted_at.is_none()
            && vcx
                .debug_bounds("browser-annotation-mark-1")
                .is_some_and(|b| f32::from(b.origin.y) <= frame_y + 110.0)
        {
            painted_at = Some(burst_end.elapsed());
        }
        if painted_at.is_some() && read_scroll_y(&vcx).is_some_and(|sy| sy >= 100.0) {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    let paint_ms = painted_at.expect("W54-P3-10: wheel burst must paint moved frame");
    assert!(
        paint_ms <= Duration::from_millis(200),
        "W54-P3-10: wheel burst frame must paint within 200 ms (took {paint_ms:?})"
    );
    std::thread::sleep(Duration::from_millis(220));
    pump(&mut vcx);
    let sy2 = read_scroll_y(&vcx).expect("OO1: scrollY recorded in document.title");
    assert!(
        sy2 >= 100.0,
        "OO1: 5-tick wheel burst must advance scrollY without extra input (got {sy2})"
    );
    let m1_y2 = f32::from(
        vcx.debug_bounds("browser-annotation-mark-1")
            .expect("OO1: mark 1 visible after second scroll")
            .origin
            .y,
    );
    let expected_m1_y = frame_y + (200.0 - sy2);
    assert!(
        (m1_y2 - expected_m1_y).abs() <= 2.0,
        "OO1: mark 1 y ({m1_y2}) must match frame_y + (200 - scrollY) ({expected_m1_y}, sy={sy2}) within ±2px"
    );

    // OO1 fresh pick on scrolled page: pick #b (doc y = 420) and assert exact ±2px alignment.
    let pt_b = gpui::point(
        frame_b.origin.x + gpui::px(120.0),
        frame_b.origin.y + gpui::px(420.0 - sy2 + 16.0),
    );
    vcx.simulate_mouse_down(pt_b, gpui::MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(pt_b, gpui::MouseButton::Left, Modifiers::none());
    let pick2_dl = Instant::now() + Duration::from_secs(8);
    while Instant::now() < pick2_dl && vcx.debug_bounds("browser-annotation-mark-2").is_none() {
        pump(&mut vcx);
        std::thread::sleep(Duration::from_millis(50));
    }
    let m2_y = f32::from(
        vcx.debug_bounds("browser-annotation-mark-2")
            .expect("OO1: fresh pick on scrolled page creates mark 2")
            .origin
            .y,
    );
    let expected_m2_y = frame_y + (420.0 - sy2);
    assert!(
        (m2_y - expected_m2_y).abs() <= 2.0,
        "OO1: fresh mark 2 y ({m2_y}) must match frame_y + (420 - scrollY) ({expected_m2_y}, sy={sy2}) within ±2px"
    );

    // NN3 (W51-P3-9): clicking badge 1 does not add mark 3 AND selects badge 1 (was mark 2).
    assert!(
        vcx.debug_bounds("browser-annotation-badge-2-selected")
            .is_some()
    );
    let badge1 = vcx
        .debug_bounds("browser-annotation-badge-1")
        .expect("NN3: badge 1");
    vcx.simulate_mouse_down(badge1.center(), gpui::MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(badge1.center(), gpui::MouseButton::Left, Modifiers::none());
    pump(&mut vcx);
    std::thread::sleep(Duration::from_millis(150));
    pump(&mut vcx);
    assert!(
        vcx.debug_bounds("browser-annotation-mark-3").is_none(),
        "NN3: clicking badge 1 must not create mark 3"
    );
    assert!(
        vcx.debug_bounds("browser-annotation-badge-1-selected")
            .is_some(),
        "NN3: clicking badge 1 must set selected_ordinal = Some(1)"
    );

    // W53-P2-1 (OO1 smooth-scroll recapture): send ArrowDown keys while `scroll-behavior: smooth`
    // is active so layout metrics move during capture, while keeping mark 2 (doc y = 420) in view,
    // then verify mark 2's drawn Y matches scrollY ±2px.
    for _ in 0..4 {
        vcx.simulate_keystrokes("down");
        pump(&mut vcx);
    }
    let kd_dl = Instant::now() + Duration::from_secs(4);
    while Instant::now() < kd_dl {
        pump(&mut vcx);
        if read_scroll_y(&vcx).is_some_and(|sy| sy > sy2 + 30.0) {
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    let settle_dl = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < settle_dl {
        pump(&mut vcx);
        let mark = vcx.debug_bounds("browser-annotation-mark-2");
        if read_scroll_y(&vcx)
            .zip(mark)
            .is_some_and(|(sy, b)| (f32::from(b.origin.y) - frame_y - 420.0 + sy).abs() <= 2.0)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let sy3 = read_scroll_y(&vcx).expect("OO1: scrollY after smooth ArrowDown");
    assert!(
        sy3 > sy2 + 30.0 && 420.0 - sy3 > 0.0,
        "W54-P3-10: ArrowDown smooth scroll precondition must hold (sy2={sy2}, sy3={sy3})"
    );
    let m2_y3 = f32::from(
        vcx.debug_bounds("browser-annotation-mark-2")
            .expect("OO1: mark 2 visible after smooth scroll")
            .origin
            .y,
    );
    let expected_m2_y3 = frame_y + (420.0 - sy3);
    assert!(
        (m2_y3 - expected_m2_y3).abs() <= 2.0,
        "OO1: smooth scroll mark 2 y ({m2_y3}) must match {expected_m2_y3} (sy={sy3}) ±2px"
    );

    // W50-P2-2 (W51-P2-2 item 1): page-initiated navigation (NOT load_url) to /nav-replace which
    // runs history.replaceState must clear annotation marks via nav_gen.
    vcx.simulate_click(pill, Modifiers::none()); // exit comment mode briefly to click #go button
    pump(&mut vcx);
    let go_pt = gpui::point(
        frame_b.origin.x + gpui::px(18.0),
        frame_b.origin.y + gpui::px(18.0),
    );
    vcx.simulate_mouse_down(go_pt, gpui::MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(go_pt, gpui::MouseButton::Left, Modifiers::none());
    let arm_dl = Instant::now() + Duration::from_secs(4);
    while Instant::now() < arm_dl
        && bp.read_with(&vcx, |b, _| b.tab_title().as_deref() != Some("ARMED"))
    {
        pump(&mut vcx);
        std::thread::sleep(Duration::from_millis(40));
    }
    assert_eq!(
        bp.read_with(&vcx, |b, _| b.tab_title()).as_deref(),
        Some("ARMED"),
        "W50-P2-2 setup: #go button click must arm the delayed navigation"
    );
    // S-010 + W50-P2-2: re-entering comment mode preserves mark 2; picking #b adds mark 3 before
    // the 3000ms page-initiated nav fires, and /nav-replace#clean clears all marks via nav_gen.
    vcx.simulate_click(pill, Modifiers::none());
    pump(&mut vcx);
    assert!(
        vcx.debug_bounds("browser-annotation-mark-2").is_some(),
        "S-010: toggling the Ask pill off and back on must preserve existing marks"
    );
    vcx.simulate_mouse_down(pt_b, gpui::MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(pt_b, gpui::MouseButton::Left, Modifiers::none());
    let pre_nav_dl = Instant::now() + Duration::from_millis(2400);
    while Instant::now() < pre_nav_dl && vcx.debug_bounds("browser-annotation-mark-3").is_none() {
        pump(&mut vcx);
        std::thread::sleep(Duration::from_millis(40));
    }
    assert!(
        vcx.debug_bounds("browser-annotation-mark-3").is_some(),
        "W50-P2-2 setup: mark 3 must exist before page-initiated navigation fires"
    );
    // The address bar can show the replaced URL (`nav_meta`) one batch before the new
    // document's first frame, whose nav generation is what clears the marks; wait for both.
    let annotations_cleared = |vcx: &mut VisualTestContext| {
        [
            "browser-annotation-mark-1",
            "browser-annotation-mark-2",
            "browser-annotation-mark-3",
        ]
        .into_iter()
        .all(|mark| vcx.debug_bounds(mark).is_none())
            && !bp.read_with(vcx, |b, _| b.is_comment_mode_active())
    };
    let nav_dl = Instant::now() + Duration::from_secs(8);
    while Instant::now() < nav_dl {
        pump(&mut vcx);
        if bp.read_with(&vcx, |b, _| {
            b.current_url()
                .is_some_and(|u| u.ends_with("/nav-replace#clean"))
        }) && annotations_cleared(&mut vcx)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        annotations_cleared(&mut vcx),
        "W50-P2-2: page-initiated nav followed by replaceState must clear annotation mode \
         (url={:?})",
        bp.read_with(&vcx, |b, _| b.current_url().map(str::to_owned))
    );
    assert_eq!(
        bp.read_with(&vcx, |b, _| b.tab_title()).as_deref(),
        Some("Replaced"),
        "W55 Live P1: /nav-replace must show its <title> 'Replaced'"
    );

    // LL2 / W54-P2-2: navigating from titled page ("Replaced") to title-less JSON must clear the
    // prior title and show only the host:port (never the full URL path) with history title == None.
    bp.update_in(&mut vcx, |b, w, cx| {
        b.load_url(format!("http://{addr}/raw-json"), w, cx);
    });
    let expected_host = addr.to_string();
    let json_dl = Instant::now() + Duration::from_secs(8);
    while Instant::now() < json_dl {
        pump(&mut vcx);
        if bp.read_with(&vcx, |b, _| {
            b.tab_title().as_deref() == Some(expected_host.as_str())
        }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        bp.read_with(&vcx, |b, _| b.tab_title()).as_deref(),
        Some(expected_host.as_str()),
        "W54-P2-2/LL2: title-less JSON tab must show host only, never prior title or path"
    );
    let hist = rt
        .browsing_history()
        .page(String::new(), None, 16)
        .map(|p| p.visits)
        .unwrap_or_default();
    let json_row = hist
        .iter()
        .find(|e| e.url.ends_with("/raw-json"))
        .expect("LL2: /raw-json history entry recorded");
    assert_eq!(
        json_row.title, None,
        "LL2: title-less JSON history row must store title == None"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// W52-P2-5 / W57-P2-2: zoom 150%: the first new frame after the zoom settles is the sharp
/// `SetViewport` capture (DPR x zoom pixels); animated `Page.screencastFrame`s then stream at
/// Chromium's host-DSF resolution with no `captureScreenshot` on the frame path (scope cut).
/// Run outside the sandbox with:
/// `cargo test -p sage-gpui --test browser_annotation_zoom_contracts r4_zoom_150_sharpness_capture_vs_screencast -- --nocapture`
#[gpui::test]
fn r4_zoom_150_sharpness_capture_vs_screencast(cx: &mut gpui::TestAppContext) {
    let _serial = serial_shared_host();
    let (dir, _rt, _state, mut vcx, bp) = mount_browser_tab(cx, "sage-w53-r4", 53);
    let addr = serve_loopback(|path| {
        let body = if path == "/zoom-anim" {
            "<!doctype html><html><head><title>ZoomAnim</title></head>\
                 <body style='margin:0;background:#fff;font-size:16px'>\
                 <div id='c'>0</div>\
                 <script>let n=0;setInterval(()=>{n++;document.getElementById('c').textContent=String(n);},80);</script>\
                 </body></html>"
        } else {
            "<!doctype html><html><head><title>ZoomStatic</title></head>\
                 <body style='margin:0;background:#fff;font-size:16px'>Static\
                 <script>const sync=()=>{document.title='ZS:'+Math.round(window.innerWidth)+':'+window.devicePixelRatio;};sync();window.addEventListener('resize',sync);</script>\
                 </body></html>"
        };
        ("text/html", body)
    });
    let pump = pump_frame;

    bp.update_in(&mut vcx, |b, w, cx| {
        b.load_url(format!("http://{addr}/zoom-static"), w, cx);
    });
    let st_dl = Instant::now() + Duration::from_secs(20);
    while Instant::now() < st_dl {
        pump(&mut vcx);
        if bp.read_with(&vcx, |b, _| {
            b.tab_title().is_some_and(|t| t.starts_with("ZS:"))
        }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let menu_pt = vcx
        .debug_bounds("browser-menu-trigger")
        .expect("menu trigger")
        .center();
    vcx.simulate_click(menu_pt, Modifiers::none());
    pump(&mut vcx);
    let mut capture_px_w = None;
    for step in 0..2 {
        let pre_ptr = bp.read_with(&vcx, |b, _| {
            b.preview_thumbnail()
                .map(|img| std::sync::Arc::as_ptr(&img) as usize)
        });
        let pre_title = bp.read_with(&vcx, |b, _| b.tab_title());
        let plus = vcx
            .debug_bounds("browser-zoom-in")
            .expect("zoom in button")
            .center();
        vcx.simulate_click(plus, Modifiers::none());
        pump(&mut vcx);
        if step == 1 {
            // W54-P3-10: capture the VERY FIRST new Arc emitted synchronously by `set_viewport`'s
            // `capture_frame()` on the static page (before any animated screencast test runs), and
            // assert the loop did not time out.
            let zoom_dl = Instant::now() + Duration::from_secs(6);
            while Instant::now() < zoom_dl {
                pump(&mut vcx);
                let cur = bp.read_with(&vcx, |b, _| {
                    b.preview_thumbnail().map(|img| {
                        (
                            std::sync::Arc::as_ptr(&img) as usize,
                            u32::from(img.size(0).width),
                        )
                    })
                });
                if let Some((cur_ptr, w)) = cur
                    && Some(cur_ptr) != pre_ptr
                {
                    capture_px_w = Some(w);
                    break;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            assert!(
                capture_px_w.is_some(),
                "W54-P3-10: step 1 zoom 150% SetViewport capture timed out"
            );
        } else {
            let step0_dl = Instant::now() + Duration::from_secs(4);
            let mut step0_ok = false;
            while Instant::now() < step0_dl {
                pump(&mut vcx);
                if bp.read_with(&vcx, |b, _| b.tab_title() != pre_title) {
                    step0_ok = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(step0_ok, "W54-P3-10: step 0 zoom 125% title sync timed out");
        }
    }
    let live_frame = vcx
        .debug_bounds("browser-live-frame")
        .expect("live frame after zoom");
    let live_img = vcx
        .debug_bounds("browser-live-img")
        .expect("OO3: live img bounds after zoom 150%");
    let draw_w = f32::from(live_img.size.width);
    let win_scale = vcx.update(|w, _| w.scale_factor());
    assert!(
        (draw_w - f32::from(live_frame.size.width)).abs() <= 8.0,
        "OO3: zoom 150% drawn img width ({draw_w}) must fill pane ({:?})",
        live_frame.size.width
    );
    let capture_px_w =
        capture_px_w.expect("R4: static captureScreenshot frame present at zoom 150%");

    bp.update_in(&mut vcx, |b, w, cx| {
        b.load_url(format!("http://{addr}/zoom-anim"), w, cx);
    });
    let za_dl = Instant::now() + Duration::from_secs(8);
    while Instant::now() < za_dl {
        pump(&mut vcx);
        if bp.read_with(&vcx, |b, _| b.tab_title().as_deref() == Some("ZoomAnim")) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let initial_ptr = bp
        .read_with(&vcx, |b, _| {
            b.preview_thumbnail()
                .map(|img| std::sync::Arc::as_ptr(&img) as usize)
        })
        .expect("R4: initial ZoomAnim frame present");
    let captures = |vcx: &VisualTestContext| bp.read_with(vcx, |b, _| b.screenshot_capture_count());
    let captures_before = captures(&vcx);
    let sc_start = Instant::now();
    let sc_dl = sc_start + Duration::from_secs(4);
    let mut screencast_min_w: Option<u32> = None;
    let mut distinct_frames = 0u32;
    let mut last_ptr = initial_ptr;
    while Instant::now() < sc_dl {
        pump(&mut vcx);
        if let Some((ptr, w)) = bp.read_with(&vcx, |b, _| {
            b.preview_thumbnail().map(|img| {
                (
                    std::sync::Arc::as_ptr(&img) as usize,
                    u32::from(img.size(0).width),
                )
            })
        }) && ptr != last_ptr
        {
            last_ptr = ptr;
            distinct_frames += 1;
            screencast_min_w = Some(screencast_min_w.map_or(w, |m| m.min(w)));
        }
        if sc_start.elapsed() >= Duration::from_secs(2) && screencast_min_w.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let captures_during_2s = captures(&vcx).saturating_sub(captures_before);
    let screencast_min_w =
        screencast_min_w.expect("R4: animated page must push a distinct screencast frame");
    let min_px_w = (0.95 * draw_w * win_scale) as u32;
    let host_dsf_min_w = (0.95 * (draw_w / 1.5) * win_scale) as u32;
    println!(
        "R4 zoom=150% draw_w={draw_w} scale={win_scale} min_px_w={min_px_w} host_dsf_min_w={host_dsf_min_w} capture_px_w={capture_px_w} screencast_min_w={screencast_min_w} distinct_frames={distinct_frames} captures_2s={captures_during_2s}"
    );
    assert!(
        capture_px_w >= min_px_w,
        "R4: first frame after zoom settles {capture_px_w} < 0.95 * {draw_w} * {win_scale} ({min_px_w})"
    );
    assert!(
        distinct_frames >= 5,
        "W57-P2-2: animated page must stream screencast frames at 150% zoom (got {distinct_frames})"
    );
    assert_eq!(
        captures_during_2s, 0,
        "W57-P2-2: streaming screencast frames must never run captureScreenshot ({distinct_frames} frames)"
    );
    assert!(
        screencast_min_w >= host_dsf_min_w,
        "W57-P2-2: every screencast frame must be at least host-DSF resolution: {screencast_min_w} < {host_dsf_min_w}"
    );
    let img_after = vcx
        .debug_bounds("browser-live-img")
        .expect("OO3: live img bounds after screencast frames");
    assert!(
        (f32::from(img_after.size.width) - f32::from(live_frame.size.width)).abs() <= 8.0,
        "OO3: zoom 150% screencast frames must still fill the pane ({:?} vs {:?})",
        img_after.size.width,
        live_frame.size.width
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn a_page_waiting_for_the_next_one_keeps_drawing_and_follows_the_pane_width(
    cx: &mut gpui::TestAppContext,
) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static ACCOUNTS_IS_SLOW: AtomicBool = AtomicBool::new(false);
    static NEXT_PAGE_SENT: AtomicBool = AtomicBool::new(false);
    let _serial = serial_shared_host();
    let (dir, _rt, _state, mut vcx, bp) = mount_browser_tab(cx, "sage-slow-next", 71);
    let addr = serve_loopback(|path| {
        if path == "/next" || (path == "/accounts" && ACCOUNTS_IS_SLOW.load(Ordering::Relaxed)) {
            std::thread::sleep(Duration::from_secs(7));
            NEXT_PAGE_SENT.store(true, Ordering::Relaxed);
        }
        let body = match path {
            "/next" => "<!doctype html><title>Next</title>",
            _ => {
                "<!doctype html><title>Accounts</title><body style='margin:0'><p id='c'></p><script>\
                 document.title=location.pathname.slice(1);\
                 navigator.locks.request('no-back-forward-cache',()=>new Promise(()=>{}));\
                 let n=0;setInterval(()=>{c.textContent=n++},100);\
                 onclick=()=>{location='http://localhost:'+location.port+'/next'}</script></body>"
            }
        };
        ("text/html", body)
    });
    let title_is = |v: &VisualTestContext, t: &str| {
        bp.read_with(v, |b, _| b.tab_title().as_deref() == Some(t))
    };
    let frame = |v: &VisualTestContext| {
        bp.read_with(v, |b, _| b.preview_thumbnail())
            .map(|img| img.id)
    };
    for way in ["link", "address", "reload", "back"] {
        ACCOUNTS_IS_SLOW.store(false, Ordering::Relaxed);
        vcx.simulate_resize(gpui::size(gpui::px(574.0), gpui::px(800.0)));
        let pages: &[&str] = if way == "back" {
            &["accounts", "other"]
        } else {
            &["accounts"]
        };
        for page in pages {
            bp.update_in(&mut vcx, |b, w, cx| {
                b.load_url(format!("http://{addr}/{page}"), w, cx)
            });
            assert!(wait_for(&mut vcx, 20, |v| title_is(v, page)));
        }
        ACCOUNTS_IS_SLOW.store(true, Ordering::Relaxed);
        NEXT_PAGE_SENT.store(false, Ordering::Relaxed);
        match way {
            "link" => {
                let page = vcx.debug_bounds("browser-live-img").expect("live page");
                vcx.simulate_click(page.center(), Modifiers::none());
            }
            "address" => bp.update_in(&mut vcx, |b, w, cx| {
                b.load_url(format!("http://{addr}/next"), w, cx)
            }),
            _ => {
                let at = vcx
                    .debug_bounds(if way == "back" {
                        "browser-back"
                    } else {
                        "browser-reload"
                    })
                    .expect("toolbar button")
                    .center();
                vcx.simulate_click(at, Modifiers::none());
            }
        }
        pump_frame(&mut vcx);
        std::thread::sleep(Duration::from_millis(500));

        vcx.simulate_resize(gpui::size(gpui::px(834.0), gpui::px(800.0)));
        let page_fills_pane = wait_for(&mut vcx, 2, |v| {
            v.debug_bounds("browser-live-img")
                .is_some_and(|b| f32::from(b.size.width) > 800.0)
        });
        assert!(
            page_fills_pane,
            "{way}: the page must follow the wider pane"
        );

        let (mut last, mut changed_at, mut longest_pause) =
            (frame(&vcx), Instant::now(), Duration::ZERO);
        let watched = Instant::now();
        while watched.elapsed() < Duration::from_secs(2) {
            pump_frame(&mut vcx);
            if frame(&vcx) != last {
                (last, changed_at) = (frame(&vcx), Instant::now());
            }
            longest_pause = longest_pause.max(changed_at.elapsed());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !NEXT_PAGE_SENT.load(Ordering::Relaxed),
            "{way}: the next page must still be loading"
        );
        assert!(
            longest_pause < Duration::from_secs(1),
            "{way}: the waiting page must keep drawing, it paused for {longest_pause:?}"
        );
        if way == "address" {
            let shown = bp.read_with(&vcx, |b, _| b.current_url().map(str::to_owned));
            assert!(
                shown.is_some_and(|u| u.ends_with("/next")),
                "the address bar must keep the address being opened"
            );
        }
        let arrived = if way == "link" || way == "address" {
            "Next"
        } else {
            "accounts"
        };
        assert!(
            wait_for(&mut vcx, 12, |v| {
                NEXT_PAGE_SENT.load(Ordering::Relaxed) && title_is(v, arrived)
            }),
            "{way}: the next page must arrive"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn scrolling_right_after_a_resize_keeps_the_zoomed_page_whole(cx: &mut gpui::TestAppContext) {
    let _serial = serial_shared_host();
    let (dir, _rt, _state, mut vcx, bp) = mount_browser_tab(cx, "sage-zoom-scroll", 73);
    let addr = serve_loopback(|_| {
        (
            "text/html",
            "<!doctype html><title>Long</title><style>html{scrollbar-width:none}\
             body{margin:0;background:#fff;height:9000px}\
             div{position:fixed;left:0;right:0;bottom:0;height:40px;background:rgb(0,200,0)}</style><div></div>\
             <script>onresize=onscroll=()=>{document.title='x'+devicePixelRatio+' y'+Math.round(scrollY)}</script>",
        )
    });
    vcx.simulate_scale_factor_change(1.0);
    vcx.simulate_resize(gpui::size(gpui::px(850.0), gpui::px(900.0)));
    bp.update_in(&mut vcx, |b, w, cx| {
        b.load_url(format!("http://{addr}/"), w, cx)
    });
    let title_is = |v: &VisualTestContext, t: &str| {
        bp.read_with(v, |b, _| b.tab_title().as_deref() == Some(t))
    };
    assert!(wait_for(&mut vcx, 20, |v| title_is(v, "Long")));
    let click = |vcx: &mut VisualTestContext, id: &'static str| {
        let at = vcx.debug_bounds(id).expect("zoom control").center();
        vcx.simulate_click(at, Modifiers::none());
        pump_frame(vcx);
    };
    click(&mut vcx, "browser-menu-trigger");
    for title in ["x1.25 y0", "x1.5 y0"] {
        click(&mut vcx, "browser-zoom-in");
        assert!(wait_for(&mut vcx, 10, |v| title_is(v, title)));
    }
    vcx.simulate_keystrokes("escape");
    let strip_is_drawn = |v: &VisualTestContext| {
        bp.read_with(v, |b, _| b.preview_thumbnail())
            .is_some_and(|img| {
                let (w, h) = (
                    u32::from(img.size(0).width) as usize,
                    u32::from(img.size(0).height) as usize,
                );
                let at = ((h - 1 - h / 100) * w + w * 3 / 10) * 4;
                img.as_bytes(0)
                    .is_some_and(|px| px[at] < 60 && px[at + 1] > 140 && px[at + 2] < 60)
            })
    };
    for step in 0..16u64 {
        let width = if step % 2 == 0 { 520.0 } else { 850.0 };
        vcx.simulate_resize(gpui::size(gpui::px(width), gpui::px(900.0)));
        pump_frame(&mut vcx);
        vcx.executor().advance_clock(Duration::from_millis(150));
        pump_frame(&mut vcx);
        let scroll_after = Duration::from_millis(60 + step * 15);
        std::thread::sleep(scroll_after);
        let at = vcx
            .debug_bounds("browser-live-img")
            .expect("live page")
            .center();
        vcx.simulate_event(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-360.0))),
            modifiers: Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            ..Default::default()
        });
        let end = format!("x1.5 y{}", (step + 1) * 360);
        assert!(
            wait_for(&mut vcx, 10, |v| title_is(v, &end)),
            "the page must scroll to {end} after {scroll_after:?}, it is at {:?}",
            bp.read_with(&vcx, |b, _| b.tab_title())
        );
        let (mut picture, mut still_since) = (None, Instant::now());
        let whole = wait_for(&mut vcx, 10, |v| {
            let now = bp
                .read_with(v, |b, _| b.preview_thumbnail())
                .map(|img| img.id);
            if now != picture {
                (picture, still_since) = (now, Instant::now());
            }
            still_since.elapsed() > Duration::from_millis(400) && strip_is_drawn(v)
        });
        assert!(
            whole,
            "scrolling {scroll_after:?} after the resize to {width} must leave the whole page drawn"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn the_last_change_after_a_resize_is_always_drawn(cx: &mut gpui::TestAppContext) {
    let _serial = serial_shared_host();
    let (dir, _rt, _state, mut vcx, bp) = mount_browser_tab(cx, "sage-last-change", 81);
    let addr = serve_loopback(|_| {
        (
            "text/html",
            "<!doctype html><title>Resize</title><body style='background:#fff'><script>\
             let wait=70;onresize=()=>{document.body.style.background='#fff';\
             setTimeout(()=>{document.body.style.background='#00c800'},wait);\
             wait=wait<190?wait+10:70}</script></body>",
        )
    });
    vcx.simulate_scale_factor_change(1.0);
    vcx.simulate_resize(gpui::size(gpui::px(700.0), gpui::px(600.0)));
    pump_frame(&mut vcx);
    bp.update_in(&mut vcx, |b, w, cx| {
        b.load_url(format!("http://{addr}/"), w, cx)
    });
    assert!(wait_for(&mut vcx, 20, |v| {
        bp.read_with(v, |b, _| b.tab_title().as_deref() == Some("Resize"))
    }));
    let shows_last_change = |v: &VisualTestContext| {
        bp.read_with(v, |b, _| b.preview_thumbnail())
            .is_some_and(|img| {
                let size = img.size(0);
                let (w, h) = (
                    u32::from(size.width) as usize,
                    u32::from(size.height) as usize,
                );
                img.as_bytes(0)
                    .is_some_and(|px| px[(h / 2 * w + w / 2) * 4 + 2] < 60)
            })
    };
    for zoom in [100, 150] {
        if zoom == 150 {
            let menu = vcx.debug_bounds("browser-menu-trigger").expect("menu");
            vcx.simulate_click(menu.center(), Modifiers::none());
            pump_frame(&mut vcx);
            for _ in 0..2 {
                let plus = vcx.debug_bounds("browser-zoom-in").expect("zoom in");
                vcx.simulate_click(plus.center(), Modifiers::none());
                pump_frame(&mut vcx);
            }
            vcx.simulate_keystrokes("escape");
        }
        for step in 0..13 {
            let width = if step % 2 == 0 { 840.0 } else { 700.0 };
            vcx.simulate_resize(gpui::size(gpui::px(width), gpui::px(600.0)));
            pump_frame(&mut vcx);
            vcx.executor().advance_clock(Duration::from_millis(150));
            std::thread::sleep(Duration::from_millis(500));
            assert!(
                wait_for(&mut vcx, 1, |v| shows_last_change(v)),
                "zoom {zoom}, step {step}: the last change is missing"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// PR03-LIVE-D1 contract: at 150% zoom with three tabs in the shared host, four narrow/wide resize
/// cycles, each after a Settings round trip (hide, lifecycle freeze of every hidden tab, theme
/// flip, show + wake, then an immediate resize), keep the page live: its resize handler re-lays it
/// out, the settled frame matches the pane and shows the fixed bottom + right marker strips, a wheel
/// scroll moves it by its full delta, and no "took too long" toast appears. Before the fix a CDP
/// `Page.setWebLifecycleState` round trip left the woken page's task queues frozen, so the pane
/// froze on an upscaled crop.
#[gpui::test]
fn d1_zoom_150_resize_cycles_keep_window_covering_and_frames_full(cx: &mut gpui::TestAppContext) {
    use sage_gpui::theme::DarkThemePreset;
    use sage_workbench_store::UiTheme;
    let _serial = serial_shared_host();
    let (dir, _rt, state, mut vcx, bp) = mount_browser_tab(cx, "sage-d1", 61);
    let addr = serve_loopback(|path| {
        let body = match path {
            "/tab-a" => "<!doctype html><title>TabA</title><body>a</body>",
            "/tab-b" => "<!doctype html><title>TabB</title><body>b</body>",
            _ => {
                "<!doctype html><html><head><title>M</title><style>\
                  html{scrollbar-width:none}body{margin:0;background:#fff;font:16px sans-serif}\
                  #b{position:fixed;left:0;right:0;bottom:0;height:40px;background:rgb(0,200,0)}\
                  #r{position:fixed;top:0;right:0;bottom:40px;width:40px;background:rgb(200,0,200)}\
                  </style></head><body style='height:4000px'>static<div id='b'></div><div id='r'></div><script>\
                  const t=()=>{document.title=['M',devicePixelRatio,innerWidth,Math.round(scrollY)].join(':');};\
                  t();addEventListener('resize',t);addEventListener('scroll',t);setInterval(t,100);</script></body></html>"
            }
        };
        ("text/html", body)
    });
    let pump = pump_frame;
    // Host scale 1.0, so the emulated surface in host DIPs is `inner x devicePixelRatio`.
    vcx.simulate_scale_factor_change(1.0);
    vcx.simulate_resize(gpui::size(gpui::px(850.0), gpui::px(900.0)));
    pump(&mut vcx);
    // Two background tabs share the host window, as in the right pane.
    let mut others = Vec::new();
    for (i, (path, title)) in [("tab-a", "TabA"), ("tab-b", "TabB")]
        .into_iter()
        .enumerate()
    {
        let o = vcx.update(|w, cx| {
            cx.new(|cx| BrowserPane::new_for_tab(state.clone(), 62 + i as u64, w, cx))
        });
        o.update_in(&mut vcx, |b, w, cx| {
            b.load_url(format!("http://{addr}/{path}"), w, cx)
        });
        let loaded = wait_for(&mut vcx, 20, |v| {
            o.read_with(v, |b, _| b.tab_title().as_deref() == Some(title))
        });
        assert!(loaded, "background tab {title} must load");
        o.update(&mut vcx, |b, cx| b.set_visible(false, cx));
        others.push(o);
    }
    bp.update_in(&mut vcx, |b, w, cx| {
        b.load_url(format!("http://{addr}/marker"), w, cx)
    });
    // Title `M:dpr:innerW:scrollY`.
    let metrics = |v: &VisualTestContext| -> Option<Vec<f64>> {
        let t = bp.read_with(v, |b, _| b.tab_title())?;
        let m: Vec<f64> = t
            .strip_prefix("M:")?
            .split(':')
            .filter_map(|n| n.parse().ok())
            .collect();
        (m.len() == 3).then_some(m)
    };
    let dpr_is =
        |v: &VisualTestContext, dpr: f64| metrics(v).is_some_and(|m| (m[0] - dpr).abs() < 0.01);
    assert!(
        wait_for(&mut vcx, 20, |v| dpr_is(v, 1.0)),
        "marker page must load at 100%"
    );
    let menu_pt = vcx
        .debug_bounds("browser-menu-trigger")
        .expect("menu trigger")
        .center();
    vcx.simulate_click(menu_pt, Modifiers::none());
    pump(&mut vcx);
    for dpr in [1.25, 1.5] {
        let plus = vcx
            .debug_bounds("browser-zoom-in")
            .expect("zoom in")
            .center();
        vcx.simulate_click(plus, Modifiers::none());
        assert!(
            wait_for(&mut vcx, 10, |v| dpr_is(v, dpr)),
            "zoom step must reach dpr {dpr}"
        );
    }
    vcx.simulate_keystrokes("escape");
    pump(&mut vcx);

    // BGRA sample: the fixed strips must sit at the frame's bottom and right edges.
    let near = |px: &[u8], rgb: [u8; 3]| {
        px[2].abs_diff(rgb[0]) < 48 && px[1].abs_diff(rgb[1]) < 48 && px[0].abs_diff(rgb[2]) < 48
    };
    let frame = |v: &VisualTestContext| {
        bp.read_with(v, |b, _| {
            b.preview_thumbnail().map(|img| {
                let (w, h) = (
                    u32::from(img.size(0).width) as usize,
                    u32::from(img.size(0).height) as usize,
                );
                let px = |x: usize, y: usize| {
                    img.as_bytes(0)
                        .map(|d| d[(y * w + x) * 4..(y * w + x) * 4 + 4].to_vec())
                        .unwrap_or_default()
                };
                let full = near(&px(w * 3 / 10, h - 1 - h / 100), [0, 200, 0])
                    && near(&px(w - 1 - w / 100, h / 2), [200, 0, 200]);
                (w, h, full)
            })
        })
    };
    let captures = |v: &VisualTestContext| bp.read_with(v, |b, _| b.screenshot_capture_count());
    let toasts = |v: &VisualTestContext| -> Vec<String> {
        state.read_with(v, |s, _| {
            s.toasts.iter().map(|t| t.message.clone()).collect()
        })
    };
    let mut dark = true;
    for cycle in 0..4 {
        if cycle > 0 {
            // Settings round trip, as the right pane runs it: the overlay hides the tab, the
            // lifecycle freezes every hidden tab after 2 s, the theme flips while they are frozen,
            // and closing the overlay shows the tab again and then wakes it.
            bp.update(&mut vcx, |b, cx| b.set_visible(false, cx));
            pump(&mut vcx);
            std::thread::sleep(Duration::from_millis(2100));
            for p in others.iter().chain([&bp]) {
                p.update(&mut vcx, |b, cx| b.set_frozen(true, cx));
            }
            pump(&mut vcx);
            dark = !dark;
            let theme = if dark { UiTheme::Dark } else { UiTheme::Light };
            state.update(&mut vcx, |s, cx| {
                s.set_theme_and_preset(theme, DarkThemePreset::Original, None, cx)
            });
            pump(&mut vcx);
            std::thread::sleep(Duration::from_millis(1000));
            bp.update(&mut vcx, |b, cx| {
                b.set_visible(true, cx);
                b.set_frozen(false, cx);
            });
            pump(&mut vcx);
        }
        for width in [300.0f32, 850.0] {
            let (caps_before, inner_before) = (captures(&vcx), metrics(&vcx).map(|m| m[1]));
            vcx.simulate_resize(gpui::size(gpui::px(width), gpui::px(900.0)));
            pump(&mut vcx);
            vcx.executor().advance_clock(Duration::from_millis(150));
            // The page's own resize handler must run: a wedged page keeps its old `innerWidth`.
            let resized = wait_for(&mut vcx, 8, |v| {
                captures(v) > caps_before && metrics(v).map(|m| m[1]) != inner_before
            });
            assert!(
                resized,
                "cycle {cycle} width {width}: the page must re-layout to the new pane; metrics = {:?}",
                metrics(&vcx)
            );
            // The settled frame must match the drawn pane's aspect and show both fixed strips; a
            // stale frame from the previous width fails the aspect, an upscaled crop the strips.
            std::thread::sleep(Duration::from_millis(500));
            pump(&mut vcx);
            let drawn = vcx
                .debug_bounds("browser-live-img")
                .map(|b| f32::from(b.size.width) / f32::from(b.size.height));
            let last = frame(&vcx);
            let ok = last.zip(drawn).is_some_and(|((w, h, full), d)| {
                full && ((w as f32 / h as f32) / d - 1.0).abs() < 0.05
            });
            assert!(
                ok,
                "cycle {cycle} width {width}: settled frame must show both markers at the pane aspect; frame (w, h, full) = {last:?}, drawn aspect = {drawn:?}"
            );
            // A wheel scroll on the narrow pane must move the page by its full delta (so its smooth
            // scroll has finished before the next resize) and paint, never time out.
            if width < 400.0 {
                let sy0 = metrics(&vcx).map(|m| m[2] + 120.0);
                let at = vcx
                    .debug_bounds("browser-live-img")
                    .expect("live img")
                    .center();
                vcx.simulate_event(gpui::ScrollEvent {
                    position: at,
                    delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-120.0))),
                    modifiers: Modifiers::none(),
                    touch_phase: gpui::TouchPhase::Moved,
                    ..Default::default()
                });
                let scrolled = wait_for(&mut vcx, 6, |v| {
                    metrics(v).zip(sy0).is_some_and(|(m, s)| m[2] >= s)
                        && frame(v).is_some_and(|f| f.2)
                });
                assert!(
                    scrolled,
                    "cycle {cycle}: wheel scroll must move the page by 120 px and paint a full frame; metrics = {:?}, toasts = {:?}",
                    metrics(&vcx),
                    toasts(&vcx)
                );
            }
            assert!(
                toasts(&vcx).is_empty(),
                "cycle {cycle} width {width}: no browser toast expected, got {:?}",
                toasts(&vcx)
            );
        }
    }
    drop(others);
    let _ = std::fs::remove_dir_all(&dir);
}

struct SplitPaneHost {
    left_w: f32,
    bp: gpui::Entity<BrowserPane>,
}

impl gpui::Render for SplitPaneHost {
    fn render(
        &mut self,
        _w: &mut gpui::Window,
        _cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _, div, px};
        div()
            .flex()
            .size_full()
            .child(div().w(px(self.left_w)).h_full().flex_shrink_0())
            .child(div().flex_1().min_w_0().h_full().child(self.bp.clone()))
    }
}

/// PR03-P3-7 contract: continuous Desktop widen/narrow drag stays 1:1 left-anchored (never
/// stretches or squishes), throttles `SetViewport` (leading + bounded trailing), samples content
/// `edge_bg` past Chromium's vertical scrollbar, preserves right-edge click & post-drag context
/// menu placement (`BD-6`), and coalesces/flushes wake captures across both real wake orders
/// with and without post-wake resize (`BD-2`, `BD-7`).
#[gpui::test]
fn p3_7_drag_resize_keeps_1to1_samples_backdrop_and_coalesces_wake(cx: &mut gpui::TestAppContext) {
    let _serial = serial_shared_host();
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let dir = std::env::temp_dir().join(format!("sage-p3-7-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let rt = BackendRuntime::open_in(dir.clone()).unwrap();
    let state = cx.new(|_| WorkbenchState::new(rt));
    let (mut bp_slot, mut host_slot) = (None, None);
    let win = cx.add_window(|w, cx| {
        let bp = cx.new(|cx| BrowserPane::new_for_tab(state.clone(), 71, w, cx));
        let host = cx.new(|_| SplitPaneHost {
            left_w: 0.0,
            bp: bp.clone(),
        });
        (bp_slot, host_slot) = (Some(bp), Some(host.clone()));
        Root::new(host, w, cx)
    });
    let (mut vcx, bp, host) = (
        VisualTestContext::from_window(win.into(), cx),
        bp_slot.unwrap(),
        host_slot.unwrap(),
    );
    let addr = serve_loopback(|path| {
        if path == "/dark-scroll" {
            return (
                "text/html",
                "<!doctype html><html><head><title>DARK</title></head>\
                 <body style='margin:0;height:3000px;background:#102030'>scroll</body></html>",
            );
        }
        (
            "text/html",
            concat!(
                "<!doctype html><html><head><title>D:0:0</title><style>",
                "html{scrollbar-width:none}body{margin:0;background:#fff}",
                "#hit{position:fixed;top:8px;right:8px;width:48px;height:48px;border:0;background:#2563eb}",
                "</style></head><body><button id='hit'></button><script>",
                "let h=0;const s=()=>{document.title='D:'+Math.round(innerWidth)+':'+h;};",
                "document.getElementById('hit').onclick=()=>{h++;s();};s();addEventListener('resize',s);",
                "</script></body></html>"
            ),
        )
    });
    let nums = |v: &VisualTestContext| -> Option<(u32, u32)> {
        let t = bp.read_with(v, |b, _| b.tab_title())?;
        let mut p = t.strip_prefix("D:")?.split(':');
        Some((p.next()?.parse().ok()?, p.next()?.parse().ok()?))
    };
    vcx.simulate_scale_factor_change(1.0);
    vcx.simulate_resize(gpui::size(gpui::px(420.0), gpui::px(700.0)));
    pump_frame(&mut vcx);
    bp.update_in(&mut vcx, |b, w, cx| {
        b.load_url(format!("http://{addr}/drag"), w, cx)
    });
    assert!(wait_for(&mut vcx, 10, |v| {
        nums(v).is_some_and(|(w, _)| w.abs_diff(420) <= 4)
    }));
    let light_bg = bp.read_with(&vcx, |b, _| b.live_frame_edge_bg()).unwrap();
    assert!(light_bg.r > 0.9 && light_bg.g > 0.9 && light_bg.b > 0.9);
    let caps0 = bp.read_with(&vcx, |b, _| b.screenshot_capture_count());
    for w in [500.0f32, 580.0, 660.0, 740.0, 820.0] {
        vcx.simulate_resize(gpui::size(gpui::px(w), gpui::px(700.0)));
        pump_frame(&mut vcx);
        let iw = f32::from(vcx.debug_bounds("browser-live-img").unwrap().size.width);
        let px_w = u32::from(
            bp.read_with(&vcx, |b, _| b.preview_thumbnail())
                .unwrap()
                .size(0)
                .width,
        ) as f32;
        assert!(
            (iw - px_w).abs() <= 2.0,
            "widen {w}: img ({iw}) must stay 1:1 with frame ({px_w})"
        );
        vcx.executor().advance_clock(Duration::from_millis(15));
    }
    assert_eq!(
        bp.read_with(&vcx, |b, _| b.synced_desktop_viewport().map(|(w, _)| w)),
        Some(500)
    );
    vcx.executor().advance_clock(Duration::from_millis(50));
    assert!(wait_for(&mut vcx, 10, |v| {
        nums(v).is_some_and(|(w, _)| w.abs_diff(820) <= 4)
    }));
    let drag_caps = bp.read_with(&vcx, |b, _| b.screenshot_capture_count()) - caps0;
    assert!(
        (1..=2).contains(&drag_caps),
        "5-step drag must throttle CDP (got {drag_caps})"
    );
    let settled_iw = f32::from(vcx.debug_bounds("browser-live-img").unwrap().size.width);
    assert!(
        (settled_iw - 820.0).abs() <= 4.0,
        "settled 1:1 width ({settled_iw})"
    );
    let fb = vcx.debug_bounds("browser-live-frame").unwrap();
    let pt = gpui::point(
        fb.origin.x + fb.size.width - gpui::px(24.0),
        fb.origin.y + gpui::px(24.0),
    );
    vcx.simulate_mouse_down(pt, gpui::MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(pt, gpui::MouseButton::Left, Modifiers::none());
    assert!(wait_for(&mut vcx, 10, |v| nums(v).is_some_and(|(_, h)| h == 1)));
    // BD-3: while stale 820 px frame sits inside narrowed 520 px pane, img stays un-squished >= 816 px.
    vcx.executor().advance_clock(Duration::from_millis(120));
    vcx.simulate_resize(gpui::size(gpui::px(520.0), gpui::px(700.0)));
    pump_frame(&mut vcx);
    assert!(f32::from(vcx.debug_bounds("browser-live-frame").unwrap().size.width) <= 524.0);
    assert!(f32::from(vcx.debug_bounds("browser-live-img").unwrap().size.width) >= 816.0);
    assert!(wait_for(&mut vcx, 10, |v| nums(v)
        .is_some_and(|(w, _)| w.abs_diff(520) <= 4)));
    assert!(
        (f32::from(vcx.debug_bounds("browser-live-img").unwrap().size.width) - 520.0).abs() <= 4.0
    );
    // BD-2 + BD-7: drive both real right-pane wake orders with post-wake resize AND no-resize wake.
    for (wake_frozen_first, next_w) in [
        (true, Some(720.0f32)),
        (false, Some(640.0f32)),
        (false, None),
    ] {
        bp.update(&mut vcx, |b, cx| {
            b.set_visible(false, cx);
            b.set_frozen(true, cx);
        });
        pump_frame(&mut vcx);
        std::thread::sleep(Duration::from_millis(100));
        let caps = bp.read_with(&vcx, |b, _| b.screenshot_capture_count());
        if let Some(w) = next_w {
            // Resize window without drawing the hidden pane, matching an unmounted pane behind Settings.
            vcx.simulate_resize(gpui::size(gpui::px(w), gpui::px(700.0)));
        }
        bp.update(&mut vcx, |b, cx| {
            if wake_frozen_first {
                b.set_frozen(false, cx);
                b.set_visible(true, cx);
            } else {
                b.set_visible(true, cx);
                b.set_frozen(false, cx);
            }
        });
        pump_frame(&mut vcx);
        assert!(wait_for(&mut vcx, 10, |v| {
            if let Some(w) = next_w {
                nums(v).is_some_and(|(iw, _)| iw.abs_diff(w as u32) <= 4)
            } else {
                bp.read_with(v, |b, _| b.screenshot_capture_count()) > caps
            }
        }));
        std::thread::sleep(Duration::from_millis(150));
        pump_frame(&mut vcx);
        let got = bp.read_with(&vcx, |b, _| b.screenshot_capture_count()) - caps;
        assert_eq!(
            got, 1,
            "wake_frozen_first={wake_frozen_first} next_w={next_w:?}: expected 1 capture, got {got}"
        );
    }
    // BD-6: shifting the live pane's origin right inside a fixed window (exact divider drag) keeps
    // surface_bounds synced so the right-click context menu anchors at the cursor with zero offset.
    vcx.executor().advance_clock(Duration::from_millis(120));
    host.update(&mut vcx, |h, cx| {
        h.left_w = 240.0;
        cx.notify();
    });
    pump_frame(&mut vcx);
    assert!(wait_for(&mut vcx, 10, |v| {
        nums(v).is_some_and(|(w, _)| w.abs_diff(400) <= 4)
    }));
    let shifted_fb = vcx.debug_bounds("browser-live-frame").unwrap();
    assert!((f32::from(shifted_fb.origin.x) - 240.0).abs() <= 2.0);
    let rclick = gpui::point(
        shifted_fb.origin.x + gpui::px(40.0),
        shifted_fb.origin.y + gpui::px(40.0),
    );
    vcx.simulate_mouse_down(rclick, gpui::MouseButton::Right, Modifiers::none());
    assert!(wait_for(&mut vcx, 6, |v| {
        v.debug_bounds("browser-page-context-menu").is_some()
    }));
    let menu = vcx.debug_bounds("browser-page-context-menu").unwrap();
    assert!(
        (f32::from(menu.origin.x) - f32::from(rclick.x)).abs() <= 12.0
            && f32::from(menu.origin.y) >= f32::from(shifted_fb.origin.y) + 30.0,
        "BD-6: context menu ({menu:?}) must anchor at cursor ({rclick:?}) after pane origin shift"
    );
    vcx.simulate_keystrokes("escape");
    pump_frame(&mut vcx);
    // BD-5: scrollable dark page with real scrollbar samples dark #102030 content, not scrollbar grey.
    bp.update_in(&mut vcx, |b, w, cx| {
        b.load_url(format!("http://{addr}/dark-scroll"), w, cx)
    });
    assert!(wait_for(&mut vcx, 10, |v| {
        bp.read_with(v, |b, _| b.tab_title().as_deref() == Some("DARK"))
    }));
    let dark_bg = bp.read_with(&vcx, |b, _| b.live_frame_edge_bg()).unwrap();
    assert!(
        dark_bg.r < 0.15 && dark_bg.g < 0.25 && dark_bg.b < 0.30,
        "scrollable dark page edge_bg must skip scrollbar and match #102030 (got {dark_bg:?})"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn the_ask_button_keeps_its_text_beside_a_chat(cx: &mut gpui::TestAppContext) {
    let _serial = serial_shared_host();
    let (_dir, _rt, _state, mut vcx, _bp) = mount_browser_tab(cx, "sage-ask-text", 61);
    for (width, shows_text) in [(461.0, true), (400.0, false)] {
        vcx.simulate_resize(gpui::size(gpui::px(width), gpui::px(700.0)));
        pump_frame(&mut vcx);
        pump_frame(&mut vcx);
        let ask = vcx.debug_bounds("browser-comment-toggle").unwrap();
        let menu = vcx.debug_bounds("browser-menu-trigger").unwrap();
        assert_eq!(ask.size.width > gpui::px(60.0), shows_text, "{ask:?}");
        assert!(menu.right() <= gpui::px(width), "{menu:?}");
    }
}
