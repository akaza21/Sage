//! Wave 51 Part A contract tests (`OO1` double-scroll + fresh scrolled pick, `OO3` zoom 150%
//! fills pane, `NN3` badge click does not add mark, `W50-P2-2` real nav + `replaceState` clears).

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Modifiers, VisualTestContext};
use gpui_component::Root;
use sage_gpui::browser::{BrowserPane, compute_physical_browser_viewport};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::state::WorkbenchState;

#[test]
fn oo3_zoom_viewport_logical_dimensions_fill_pane_across_all_scales() {
    for dpr in [1.0_f64, 1.5_f64, 2.0_f64] {
        for zoom_pct in [50u32, 75, 100, 125, 150, 200] {
            let vp = compute_physical_browser_viewport(
                true,
                (1024, 720),
                Some((900.0, 700.0)),
                zoom_pct,
                dpr,
            );
            let draw_w = (f64::from(vp.css_width) * vp.zoom).round();
            let draw_h = (f64::from(vp.css_height) * vp.zoom).round();
            assert!(
                (draw_w - 900.0).abs() <= 2.0 && (draw_h - 700.0).abs() <= 2.0,
                "OO3: dpr={dpr} zoom={zoom_pct}% must fill 900x700 pane, got {draw_w}x{draw_h}"
            );
        }
    }
}

/// Real-Chromium GPUI end-to-end contract test covering OO1 (double scroll + fresh pick on
/// scrolled page), NN3 (badge click does not add mark), W50-P2-2 (nav + replaceState clears),
/// and OO3 (zoom 150% fills pane). Run outside the sandbox with:
/// `cargo test -p sage-gpui --test browser_annotation_zoom_contracts w51_part_a_live_chromium_oo1_double_scroll_oo3_zoom_nn3_badge_and_p2_2_nav_clear -- --nocapture`
#[gpui::test]
fn w51_part_a_live_chromium_oo1_double_scroll_oo3_zoom_nn3_badge_and_p2_2_nav_clear(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let _srv = std::thread::spawn(move || {
        for stream in listener.incoming().take(32).flatten() {
            let mut s = stream;
            let mut buf = [0u8; 4096];
            let Ok(n) = s.read(&mut buf) else { continue };
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("/");
            let body = match path {
                "/nav-replace" => {
                    "<!doctype html><html><head><title>Replaced</title></head><body>\
                     <script>history.replaceState(null,'','/nav-replace#clean');</script>\
                     <h1>Done</h1></body></html>"
                }
                _ => {
                    "<!doctype html><html><head><title>ScrollTest</title></head>\
                     <body style='margin:0;height:2400px;background:#fff'>\
                     <div style='height:200px'></div>\
                     <div id='a' style='margin-left:40px;width:240px;height:40px;background:#ddd'>Alpha Link</div>\
                     <div style='height:180px'></div>\
                     <div id='b' style='margin-left:40px;width:240px;height:40px;background:#ccc'>Beta Link</div>\
                     </body></html>"
                }
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = s.write_all(resp.as_bytes());
        }
    });

    let dir = std::env::temp_dir().join(format!("sage-w51-a-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let rt = BackendRuntime::open_in(dir.clone()).unwrap();
    let state = cx.new(|_| WorkbenchState::new(rt));
    let mut slot = None;
    let win = cx.add_window(|w, cx| {
        let bp = cx.new(|cx| BrowserPane::new_for_tab(state.clone(), 51, w, cx));
        slot = Some(bp.clone());
        Root::new(bp, w, cx)
    });
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    let bp = slot.unwrap();
    let pump = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    };

    bp.update_in(&mut vcx, |b, w, cx| {
        b.load_url(format!("http://{addr}/scroll"), w, cx);
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        pump(&mut vcx);
        if vcx.debug_bounds("browser-live-img").is_some()
            && bp.read_with(&vcx, |b, _| b.tab_title().as_deref() == Some("ScrollTest"))
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    let frame_b = vcx
        .debug_bounds("browser-live-frame")
        .expect("live frame mounted");

    // Enter annotation mode and pick #a at scroll 0.
    let pill = vcx
        .debug_bounds("browser-comment-toggle")
        .expect("Ask pill")
        .center();
    vcx.simulate_click(pill, Modifiers::none());
    pump(&mut vcx);
    let pt_a = gpui::point(
        frame_b.origin.x + gpui::px(100.0),
        frame_b.origin.y + gpui::px(220.0),
    );
    vcx.simulate_mouse_down(pt_a, gpui::MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(pt_a, gpui::MouseButton::Left, Modifiers::none());
    let pick_dl = Instant::now() + Duration::from_secs(8);
    while Instant::now() < pick_dl && vcx.debug_bounds("browser-annotation-mark-1").is_none() {
        pump(&mut vcx);
        std::thread::sleep(Duration::from_millis(50));
    }
    let m1_y0 = f32::from(
        vcx.debug_bounds("browser-annotation-mark-1")
            .expect("OO1: mark 1 at scroll 0")
            .origin
            .y,
    );

    // OO1: scroll twice via wheel events and verify mark 1 shifts after the SECOND scroll.
    let mut y_after_first = m1_y0;
    for step in 0..2 {
        vcx.simulate_event(gpui::ScrollEvent {
            position: frame_b.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-80.0))),
            modifiers: Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            ..Default::default()
        });
        let sd = Instant::now() + Duration::from_secs(3);
        while Instant::now() < sd {
            pump(&mut vcx);
            if let Some(b) = vcx.debug_bounds("browser-annotation-mark-1") {
                let y = f32::from(b.origin.y);
                if (step == 0 && y < m1_y0 - 20.0) || (step == 1 && y < y_after_first - 20.0) {
                    if step == 0 {
                        y_after_first = y;
                    }
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let m1_y2 = f32::from(
        vcx.debug_bounds("browser-annotation-mark-1")
            .expect("OO1: mark 1 visible after second scroll")
            .origin
            .y,
    );
    assert!(
        m1_y2 < y_after_first - 20.0,
        "OO1: mark 1 must update after the SECOND scroll (y0={m1_y0}, y1={y_after_first}, y2={m1_y2})"
    );

    // NN3: badge click does not add a new mark.
    let badge1 = vcx
        .debug_bounds("browser-annotation-badge-1")
        .expect("NN3: badge 1");
    vcx.simulate_mouse_down(badge1.center(), gpui::MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(badge1.center(), gpui::MouseButton::Left, Modifiers::none());
    pump(&mut vcx);
    std::thread::sleep(Duration::from_millis(150));
    pump(&mut vcx);
    assert!(
        vcx.debug_bounds("browser-annotation-mark-2").is_none(),
        "NN3: clicking badge 1 must not create mark 2"
    );

    // OO1 fresh pick on scrolled page: click #b (doc y=420, scrolled ~160 -> screen y~260) and
    // assert mark 2 draws near the clicked screen y (NOT offset lower by stale scrollY).
    let pt_b = gpui::point(
        frame_b.origin.x + gpui::px(100.0),
        frame_b.origin.y + gpui::px(270.0),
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
    assert!(
        (m2_y - f32::from(pt_b.y)).abs() <= 60.0,
        "OO1: fresh mark 2 y ({m2_y}) must align with clicked screen y ({:?}), not stale scroll",
        pt_b.y
    );

    // W50-P2-2: real navigation to a destination that runs history.replaceState clears marks.
    bp.update_in(&mut vcx, |b, w, cx| {
        b.load_url(format!("http://{addr}/nav-replace"), w, cx);
    });
    let nav_dl = Instant::now() + Duration::from_secs(8);
    while Instant::now() < nav_dl {
        pump(&mut vcx);
        if bp.read_with(&vcx, |b, _| {
            b.current_url()
                .is_some_and(|u| u.ends_with("/nav-replace#clean"))
        }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        vcx.debug_bounds("browser-annotation-mark-1").is_none()
            && !bp.read_with(&vcx, |b, _| b.is_comment_mode_active()),
        "W50-P2-2: real nav followed by replaceState must clear annotation marks"
    );

    // OO3: Zoom + twice to 150% -> drawn image must still fill browser-live-frame bounds.
    let menu_pt = vcx
        .debug_bounds("browser-menu-trigger")
        .expect("menu trigger")
        .center();
    vcx.simulate_click(menu_pt, Modifiers::none());
    pump(&mut vcx);
    for _ in 0..2 {
        let plus = vcx
            .debug_bounds("browser-zoom-in")
            .expect("zoom in button")
            .center();
        vcx.simulate_click(plus, Modifiers::none());
        pump(&mut vcx);
    }
    std::thread::sleep(Duration::from_millis(500));
    pump(&mut vcx);
    let live_frame = vcx
        .debug_bounds("browser-live-frame")
        .expect("live frame after zoom");
    let live_img = vcx
        .debug_bounds("browser-live-img")
        .expect("OO3: live img bounds after zoom 150%");
    assert!(
        (f32::from(live_img.size.width) - f32::from(live_frame.size.width)).abs() <= 8.0,
        "OO3: zoom 150% drawn img width ({:?}) must fill pane ({:?}), not shrink to 2/3",
        live_img.size.width,
        live_frame.size.width
    );

    let _ = std::fs::remove_dir_all(&dir);
}
