mod browser_pane;

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use browser_pane::*;
use gpui::{
    AppContext as _, Bounds, Context, Entity, IntoElement, Modifiers, MouseButton, ParentElement,
    Pixels, Point, Render, ScrollDelta, ScrollEvent, Styled, TestAppContext, VisualTestContext,
    Window, div, point, px, size,
};
use gpui_component::Root;
use sage_gpui_core::browser::BrowserPane;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::DarkThemePreset;
use sage_test_support::TestTempDir;
use sage_workbench_store::UiTheme;

const MARK_1: &str = "browser-annotation-mark-1";
const MARK_2: &str = "browser-annotation-mark-2";
const MARK_3: &str = "browser-annotation-mark-3";

fn bounds(vcx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    let bounds = vcx.debug_bounds(selector);
    bounds.unwrap_or_else(|| panic!("{selector} is not shown"))
}

fn width(vcx: &mut VisualTestContext, selector: &'static str) -> f32 {
    bounds(vcx, selector).size.width.into()
}

fn wheel(vcx: &mut VisualTestContext, position: Point<Pixels>, distance: f32) {
    vcx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(-distance))),
        ..Default::default()
    });
    draw(vcx);
}

fn captures(vcx: &VisualTestContext, pane: &Entity<BrowserPane>) -> u64 {
    pane.read_with(vcx, |pane, _| pane.screenshot_capture_count())
}

fn frame(vcx: &VisualTestContext, pane: &Entity<BrowserPane>) -> Arc<gpui::RenderImage> {
    let frame = pane.read_with(vcx, |pane, _| pane.preview_thumbnail());
    frame.expect("a page is drawn")
}

fn frame_width(vcx: &VisualTestContext, pane: &Entity<BrowserPane>) -> f32 {
    u32::from(frame(vcx, pane).size(0).width) as f32
}

fn title_numbers(vcx: &VisualTestContext, pane: &Entity<BrowserPane>) -> Option<[f32; 3]> {
    let title = title(vcx, pane);
    let numbers = title.strip_prefix("N:")?.split(':');
    let numbers: Vec<f32> = numbers.filter_map(|n| n.parse().ok()).collect();
    numbers.try_into().ok()
}

#[gpui::test]
fn marks_follow_the_page_until_it_goes_to_another_one(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let leave = Arc::new(Barrier::new(2));
    let left = Arc::clone(&leave);
    let port = serve(move |path, _| match path {
        "/leave" => {
            left.wait();
            html("")
        }
        "/next" => html(
            "<title>Soon</title><script>history.replaceState(null,'','/next#clean');setTimeout(()=>{document.title='Next'},1500)</script>",
        ),
        "/data" => response("Content-Type: application/json", r#"{"ok":true}"#),
        _ => html(
            "<!doctype html><html style='scroll-behavior:smooth'><title>0</title>\
             <body style='margin:0;height:2400px;background:#fff'>\
             <button onclick=\"document.title='leaving';fetch('/leave').then(()=>location='/next')\" style='position:fixed;top:0;left:0;width:36px;height:36px'></button>\
             <div style='position:absolute;top:200px;left:60px;width:240px;height:40px;background:#ddd'>Alpha</div>\
             <div style='position:absolute;top:420px;left:60px;width:240px;height:40px;background:#ccc'>Beta</div>\
             <script>addEventListener('scroll',()=>{document.title=Math.round(scrollY)});\
             addEventListener('keydown',e=>{e.preventDefault();scrollBy(0,120)})</script></html>",
        ),
    });
    let folder = TestTempDir::new("sage-page-marks");
    let runtime = BackendRuntime::open_in(folder.to_owned()).unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    let url = |path: &str| format!("http://127.0.0.1:{port}/{path}");
    load(vcx, &pane, &url("page"));
    wait_for_title(vcx, &pane, "0");
    wait_for(vcx, "the page is drawn", |vcx| {
        shown(vcx, "browser-live-img")
    });
    let page = bounds(vcx, "browser-live-frame");
    let scrolled = |vcx: &VisualTestContext| title(vcx, &pane).parse::<f32>().unwrap_or(0.);
    let follows = |vcx: &mut VisualTestContext, mark, top: f32| {
        let expected = f32::from(page.origin.y) + top - scrolled(vcx);
        vcx.debug_bounds(mark)
            .is_some_and(|mark| (f32::from(mark.origin.y) - expected).abs() <= 2.)
    };

    click(vcx, "browser-comment-toggle");
    click_at(vcx, page.origin + point(px(120.), px(220.)));
    wait_for(vcx, "the first mark", |vcx| follows(vcx, MARK_1, 200.));
    for _ in 0..5 {
        wheel(vcx, page.center(), 32.);
    }
    wait_for(vcx, "the first mark moves with the page", |vcx| {
        scrolled(vcx) >= 100. && follows(vcx, MARK_1, 200.)
    });
    std::thread::sleep(Duration::from_millis(220));
    draw(vcx);
    let beta = page.origin + point(px(120.), px(436. - scrolled(vcx)));
    click_at(vcx, beta);
    wait_for(vcx, "a mark on the scrolled page", |vcx| {
        follows(vcx, MARK_2, 420.)
    });

    assert!(shown(vcx, "browser-annotation-badge-2-selected"));
    click(vcx, "browser-annotation-badge-1");
    std::thread::sleep(Duration::from_millis(150));
    draw(vcx);
    assert!(shown(vcx, "browser-annotation-badge-1-selected"));
    assert!(!shown(vcx, MARK_3), "a click on a number adds no mark");

    let before = scrolled(vcx);
    vcx.simulate_keystrokes("down");
    wait_for(vcx, "the second mark moves with a smooth scroll", |vcx| {
        scrolled(vcx) >= before + 120. && follows(vcx, MARK_2, 420.)
    });

    click(vcx, "browser-comment-toggle");
    click_at(vcx, page.origin + point(px(18.), px(18.)));
    wait_for_title(vcx, &pane, "leaving");
    click(vcx, "browser-comment-toggle");
    assert!(shown(vcx, MARK_2), "marks survive leaving comment mode");
    click_at(vcx, beta);
    wait_for(vcx, "a third mark", |vcx| shown(vcx, MARK_3));
    leave.wait();
    wait_for_title(vcx, &pane, "Next");
    wait_for(vcx, "no mark on the next page", |vcx| {
        let commenting = pane.read_with(vcx, |pane, _| pane.is_comment_mode_active());
        !commenting
            && [MARK_1, MARK_2, MARK_3]
                .iter()
                .all(|mark| !shown(vcx, mark))
    });

    load(vcx, &pane, &url("data"));
    wait_for_title(vcx, &pane, &format!("127.0.0.1:{port}"));
    let history = runtime.browsing_history().page(String::new(), None, 16);
    let visits = history.unwrap().visits;
    let data = visits.iter().find(|visit| visit.url.ends_with("/data"));
    assert_eq!(data.unwrap().title, None, "the title of the page before");
}

#[gpui::test]
fn a_zoomed_page_is_sharp_and_its_moving_pictures_need_no_captures(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let port = serve(|path, _| match path {
        "/moving" => html(
            "<title>Moving</title><div id='n'></div><script>let n=0;const t=setInterval(()=>{document.getElementById('n').textContent=n++},16);\
             addEventListener('click',e=>{if(Math.hypot(e.clientX-innerWidth/2,e.clientY-innerHeight/2)>20)return;clearInterval(t);document.documentElement.style.background='#0c0'})</script>",
        ),
        _ => html(
            "<title>1</title><script>addEventListener('resize',()=>{document.title=devicePixelRatio/devicePixelRatio0});const devicePixelRatio0=devicePixelRatio</script>",
        ),
    });
    let folder = TestTempDir::new("sage-page-zoom");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    load(vcx, &pane, &format!("http://127.0.0.1:{port}/still"));
    wait_for_title(vcx, &pane, "1");
    click(vcx, "browser-menu-trigger");
    click(vcx, "browser-zoom-in");
    wait_for_title(vcx, &pane, "1.25");
    let before = Arc::as_ptr(&frame(vcx, &pane));
    click(vcx, "browser-zoom-in");
    wait_for(vcx, "a picture at 150%", |vcx| {
        Arc::as_ptr(&frame(vcx, &pane)) != before
    });
    let drawn = width(vcx, "browser-live-img");
    let scale = vcx.update(|window, _| window.scale_factor());
    assert!(frame_width(vcx, &pane) >= 0.95 * drawn * scale);
    let pane_width = width(vcx, "browser-live-frame");
    assert!((drawn - pane_width).abs() <= 8., "{drawn} of {pane_width}");

    load(vcx, &pane, &format!("http://127.0.0.1:{port}/moving"));
    wait_for_title(vcx, &pane, "Moving");
    let wait_for_pictures = |vcx: &mut VisualTestContext, wanted: i32| {
        let mut last = Arc::as_ptr(&frame(vcx, &pane));
        let mut pictures = 0;
        wait_for(vcx, "new pictures", |vcx| {
            let new = frame(vcx, &pane);
            assert!(frame_width(vcx, &pane) >= 0.95 * drawn * scale);
            pictures += i32::from(last != Arc::as_ptr(&new));
            last = Arc::as_ptr(&new);
            pictures >= wanted
        });
    };
    wait_for_pictures(vcx, 2);
    let captured = captures(vcx, &pane);
    wait_for_pictures(vcx, 5);
    assert_eq!(captures(vcx, &pane), captured);
    let middle = bounds(vcx, "browser-live-frame").center();
    click_at(vcx, middle);
    wait_for(vcx, "the last change", |vcx| {
        let picture = frame(vcx, &pane);
        let last_pixel = picture.as_bytes(0).unwrap().last_chunk::<4>().unwrap();
        last_pixel[1] > 150 && last_pixel[0] < 100
    });
}

#[gpui::test]
fn a_page_stays_alive_after_settings_hid_and_froze_it(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let port = serve(|path, _| match path {
        "/other" => html("<title>Other</title>"),
        _ => html(
            "<!doctype html><title>N</title><style>html{scrollbar-width:none}body{margin:0;height:4000px;background:#fff}\
             #b{position:fixed;left:0;right:0;bottom:0;height:40px;background:rgb(0,200,0)}\
             #r{position:fixed;top:0;right:0;bottom:40px;width:40px;background:rgb(200,0,200)}</style>\
             <div id='b'></div><div id='r'></div>\
             <script>const show=()=>{document.title=['N',devicePixelRatio,innerWidth,Math.round(scrollY)].join(':')};show();addEventListener('resize',show);addEventListener('scroll',show);setInterval(show,100)</script>",
        ),
    });
    let folder = TestTempDir::new("sage-frozen-page");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    vcx.simulate_scale_factor_change(1.);
    vcx.simulate_resize(size(px(850.), px(900.)));
    let other = vcx
        .update(|window, cx| cx.new(|cx| BrowserPane::new_for_tab(state.clone(), 2, window, cx)));
    load(vcx, &other, &format!("http://127.0.0.1:{port}/other"));
    wait_for_title(vcx, &other, "Other");
    other.update(vcx, |pane, cx| pane.set_visible(false, cx));
    load(vcx, &pane, &format!("http://127.0.0.1:{port}/page"));
    let wait_for_zoom = |vcx: &mut VisualTestContext, zoom: f32| {
        wait_for(vcx, "the zoom", |vcx| {
            title_numbers(vcx, &pane).is_some_and(|[ratio, ..]| (ratio - zoom).abs() < 0.01)
        });
    };
    wait_for_zoom(vcx, 1.);
    click(vcx, "browser-menu-trigger");
    for zoom in [1.25, 1.5] {
        click(vcx, "browser-zoom-in");
        wait_for_zoom(vcx, zoom);
    }
    vcx.simulate_keystrokes("escape");
    draw(vcx);

    let whole_page_fills_the_pane = |vcx: &mut VisualTestContext| {
        let picture = frame(vcx, &pane);
        let area = picture.size(0);
        let (w, h) = (usize::from(area.width), usize::from(area.height));
        let is = |x: usize, y: usize, [r, g, b]: [u8; 3]| {
            let pixel = &picture.as_bytes(0).unwrap()[(y * w + x) * 4..][..3];
            let wanted = [b, g, r];
            pixel.iter().zip(wanted).all(|(p, c)| p.abs_diff(c) < 48)
        };
        let drawn = bounds(vcx, "browser-live-img").size;
        is(w * 3 / 10, h - 1 - h / 100, [0, 200, 0])
            && is(w - 1 - w / 100, h / 2, [200, 0, 200])
            && ((w as f32 / h as f32) / (drawn.width / drawn.height) - 1.).abs() < 0.05
    };
    for (round, theme) in [UiTheme::Light, UiTheme::Dark, UiTheme::Light]
        .into_iter()
        .enumerate()
    {
        pane.update(vcx, |pane, cx| pane.set_visible(false, cx));
        draw(vcx);
        std::thread::sleep(Duration::from_millis(2100));
        for pane in [&other, &pane] {
            pane.update(vcx, |pane, cx| pane.set_frozen(true, cx));
        }
        state.update(vcx, |state, cx| {
            state.set_theme_and_preset(theme, DarkThemePreset::Original, None, cx);
        });
        draw(vcx);
        std::thread::sleep(Duration::from_secs(1));
        pane.update(vcx, |pane, cx| {
            pane.set_visible(true, cx);
            pane.set_frozen(false, cx);
        });
        draw(vcx);
        for width in [300., 850.] {
            let step = format!("round {round}, width {width}");
            let laid_out = title_numbers(vcx, &pane).map(|[_, width, _]| width);
            vcx.simulate_resize(size(px(width), px(900.)));
            draw(vcx);
            vcx.executor().advance_clock(Duration::from_millis(150));
            wait_for(vcx, &format!("{step}: a new layout"), |vcx| {
                title_numbers(vcx, &pane).map(|[_, width, _]| width) != laid_out
                    && whole_page_fills_the_pane(vcx)
            });
            if width == 300. {
                let [_, _, top] = title_numbers(vcx, &pane).unwrap();
                let position = bounds(vcx, "browser-live-img").center();
                wheel(vcx, position, 120.);
                wait_for(vcx, &format!("{step}: scrolling"), |vcx| {
                    title_numbers(vcx, &pane).is_some_and(|[_, _, now]| now >= top + 120.)
                        && whole_page_fills_the_pane(vcx)
                });
            }
            let toasts = state.read_with(vcx, |state, _| {
                let messages = state.toasts.iter().map(|toast| toast.message.clone());
                messages.collect::<Vec<_>>()
            });
            assert!(toasts.is_empty(), "{step}: {toasts:?}");
        }
    }
}

struct PaneBesideSpace {
    space: f32,
    pane: Entity<BrowserPane>,
}

impl Render for PaneBesideSpace {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .size_full()
            .child(div().w(px(self.space)).h_full().flex_shrink_0())
            .child(div().flex_1().min_w_0().h_full().child(self.pane.clone()))
    }
}

#[gpui::test]
fn resizing_never_stretches_the_page_and_clicks_still_hit(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let port = serve(|_, _| {
        html(
            "<!doctype html><title>N</title><style>html{scrollbar-width:none}body{margin:0;background:#fff}</style>\
             <button onclick='clicks++;show()' style='position:fixed;top:8px;right:8px;width:48px;height:48px'></button>\
             <script>let clicks=0;const show=()=>{document.title=['N',1,innerWidth,clicks].join(':')};show();addEventListener('resize',show)</script>",
        )
    });
    let folder = TestTempDir::new("sage-page-resize");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let mut views = None;
    let window = cx.add_window(|window, cx| {
        let pane = cx.new(|cx| BrowserPane::new_for_tab(state.clone(), 1, window, cx));
        let beside = PaneBesideSpace { space: 0., pane };
        let split = cx.new(|_| beside);
        views = Some((split.read(cx).pane.clone(), split.clone()));
        Root::new(split, window, cx)
    });
    let (pane, split) = views.unwrap();
    let vcx = &mut VisualTestContext::from_window(window.into(), cx);
    let wait_for_width = |vcx: &mut VisualTestContext, wanted: f32| {
        wait_for(vcx, &format!("a page {wanted} wide"), |vcx| {
            title_numbers(vcx, &pane).is_some_and(|[_, width, _]| (width - wanted).abs() <= 4.)
        });
    };
    let resize = |vcx: &mut VisualTestContext, width: f32| {
        vcx.simulate_resize(size(px(width), px(700.)));
    };
    vcx.simulate_scale_factor_change(1.);
    resize(vcx, 420.);
    draw(vcx);
    load(vcx, &pane, &format!("http://127.0.0.1:{port}/"));
    wait_for_width(vcx, 420.);

    let before = captures(vcx, &pane);
    for wider in [500., 580., 660., 740., 820.] {
        resize(vcx, wider);
        draw(vcx);
        let drawn = width(vcx, "browser-live-img");
        let picture = frame_width(vcx, &pane);
        assert!((drawn - picture).abs() <= 2., "{wider}: {drawn} {picture}");
        vcx.executor().advance_clock(Duration::from_millis(15));
    }
    vcx.executor().advance_clock(Duration::from_millis(50));
    wait_for_width(vcx, 820.);
    let taken = captures(vcx, &pane) - before;
    assert!((1..=2).contains(&taken), "{taken} captures for one drag");
    let page = bounds(vcx, "browser-live-frame");
    click_at(vcx, page.top_right() + point(px(-24.), px(24.)));
    wait_for(vcx, "a click at the right edge", |vcx| {
        title_numbers(vcx, &pane).is_some_and(|[_, _, clicks]| clicks == 1.)
    });
    vcx.executor().advance_clock(Duration::from_millis(120));
    resize(vcx, 520.);
    draw(vcx);
    assert!(width(vcx, "browser-live-img") >= 816., "squeezed picture");
    wait_for_width(vcx, 520.);

    for (thaw_first, wider) in [(true, Some(720.)), (false, Some(640.)), (false, None)] {
        pane.update(vcx, |pane, cx| {
            pane.set_visible(false, cx);
            pane.set_frozen(true, cx);
        });
        draw(vcx);
        std::thread::sleep(Duration::from_millis(100));
        let before = captures(vcx, &pane);
        if let Some(wider) = wider {
            resize(vcx, wider);
        }
        pane.update(vcx, |pane, cx| {
            if thaw_first {
                pane.set_frozen(false, cx);
                pane.set_visible(true, cx);
            } else {
                pane.set_visible(true, cx);
                pane.set_frozen(false, cx);
            }
        });
        wait_for(vcx, "a picture after waking", |vcx| {
            captures(vcx, &pane) > before
        });
        if let Some(wider) = wider {
            wait_for_width(vcx, wider);
        }
        std::thread::sleep(Duration::from_millis(150));
        draw(vcx);
        let taken = captures(vcx, &pane) - before;
        assert_eq!(taken, 1, "thaw first {thaw_first}, wider {wider:?}");
    }

    vcx.executor().advance_clock(Duration::from_millis(120));
    split.update(vcx, |split, cx| {
        split.space = 240.;
        cx.notify();
    });
    wait_for_width(vcx, 400.);
    let cursor = bounds(vcx, "browser-live-frame").origin + point(px(40.), px(40.));
    vcx.simulate_mouse_down(cursor, MouseButton::Right, Modifiers::none());
    wait_for(vcx, "the page menu", |vcx| {
        shown(vcx, "browser-page-context-menu")
    });
    let menu = bounds(vcx, "browser-page-context-menu").origin;
    assert!((menu.x - cursor.x).abs() <= px(12.), "{menu:?} {cursor:?}");
}

#[gpui::test]
fn the_address_being_opened_stays_when_the_page_before_it_changes_its_own(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let moved = Arc::new(AtomicBool::new(false));
    let has_moved = Arc::clone(&moved);
    let port = serve(move |path, _| {
        if path == "/slow" {
            std::thread::sleep(Duration::from_secs(5));
            return response("Content-Type: text/html", "<title>Slow</title>");
        }
        has_moved.fetch_or(path == "/told", Relaxed);
        response(
            "Content-Type: text/html",
            "<title>Old</title><p id='c'></p><script>let n=0;setInterval(()=>{c.textContent=n++},100);\
             setTimeout(()=>{history.pushState({},'','/moved');document.title='Moved';fetch('/told')},2000)</script>",
        )
    });
    let folder = TestTempDir::new("sage-address-kept");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    load(vcx, &pane, &format!("http://127.0.0.1:{port}/old"));
    wait_for_title(vcx, &pane, "Old");
    let slow = format!("http://127.0.0.1:{port}/slow");
    load(vcx, &pane, &slow);
    wait_for(vcx, "the old page's own change", |vcx| {
        moved.load(Relaxed) && title(vcx, &pane) == "Moved"
    });
    let address = pane.read_with(vcx, |pane, _| pane.current_url().map(str::to_owned));
    assert_eq!(address, Some(slow));
    wait_for_title(vcx, &pane, "Slow");
}

#[gpui::test]
fn a_page_waiting_for_the_next_one_keeps_drawing_and_follows_the_pane_width(
    cx: &mut TestAppContext,
) {
    let _chromium = claim_shared_chromium(cx);
    let [slow, sent] = [(); 2].map(|()| Arc::new(AtomicBool::new(false)));
    let (is_slow, is_sent) = (Arc::clone(&slow), Arc::clone(&sent));
    let port = serve(move |path, _| {
        if path == "/next" || (path == "/accounts" && is_slow.load(Relaxed)) {
            std::thread::sleep(Duration::from_secs(7));
            is_sent.store(true, Relaxed);
        }
        let page = match path {
            "/next" => "<title>Next</title>",
            _ => {
                "<!doctype html><body style='margin:0'><p id='c'></p><script>\
                 document.title=location.pathname.slice(1);\
                 navigator.locks.request('no-back-forward-cache',()=>new Promise(()=>{}));\
                 let n=0;setInterval(()=>{c.textContent=n++},100);\
                 onclick=()=>{location='http://localhost:'+location.port+'/next'}</script></body>"
            }
        };
        response("Content-Type: text/html\r\nCache-Control: no-store", page)
    });
    let folder = TestTempDir::new("sage-slow-next");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    let url = |path: &str| format!("http://127.0.0.1:{port}/{path}");
    for (way, arrived) in [
        ("link", "Next"),
        ("address", "Next"),
        ("browser-reload", "accounts"),
        ("browser-back", "accounts"),
    ] {
        slow.store(false, Relaxed);
        vcx.simulate_resize(size(px(574.), px(800.)));
        load(vcx, &pane, &url("accounts"));
        wait_for_title(vcx, &pane, "accounts");
        if way == "browser-back" {
            load(vcx, &pane, &url("other"));
            wait_for_title(vcx, &pane, "other");
        }
        wait_for(vcx, "the page is drawn", |vcx| {
            shown(vcx, "browser-live-img")
        });
        slow.store(true, Relaxed);
        sent.store(false, Relaxed);
        match way {
            "link" => click(vcx, "browser-live-img"),
            "address" => load(vcx, &pane, &url("next")),
            button => click(vcx, button),
        }
        std::thread::sleep(Duration::from_millis(500));

        vcx.simulate_resize(size(px(834.), px(800.)));
        wait_for(vcx, "a page as wide as the pane", |vcx| {
            width(vcx, "browser-live-img") > 800.
        });
        let mut last = Arc::as_ptr(&frame(vcx, &pane));
        for _ in 0..3 {
            wait_for(vcx, "a new picture", |vcx| {
                let new = Arc::as_ptr(&frame(vcx, &pane));
                std::mem::replace(&mut last, new) != new
            });
        }
        assert!(!sent.load(Relaxed), "{way}: drawn while the next loads");
        if way == "address" {
            let address = pane.read_with(vcx, |pane, _| pane.current_url().map(str::to_owned));
            assert_eq!(address, Some(url("next")), "the address being opened");
        }
        wait_for(vcx, &format!("{way}: the next page"), |vcx| {
            sent.load(Relaxed) && title(vcx, &pane) == arrived
        });
    }
}

#[gpui::test]
fn scrolling_right_after_a_resize_keeps_the_zoomed_page_whole(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let port = serve(|_, _| {
        html(
            "<!doctype html><title>Long</title><style>html{scrollbar-width:none}\
             body{margin:0;background:#fff;height:9000px}\
             div{position:fixed;left:0;right:0;bottom:0;height:40px;background:rgb(0,200,0)}</style><div></div>\
             <script>onresize=onscroll=()=>{document.title='x'+devicePixelRatio+' y'+Math.round(scrollY)}</script>",
        )
    });
    let folder = TestTempDir::new("sage-zoom-scroll");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    vcx.simulate_scale_factor_change(1.);
    vcx.simulate_resize(size(px(850.), px(900.)));
    load(vcx, &pane, &format!("http://127.0.0.1:{port}/"));
    wait_for_title(vcx, &pane, "Long");
    click(vcx, "browser-menu-trigger");
    for zoomed in ["x1.25 y0", "x1.5 y0"] {
        click(vcx, "browser-zoom-in");
        wait_for_title(vcx, &pane, zoomed);
    }
    vcx.simulate_keystrokes("escape");
    for step in 0..16u16 {
        let wide = if step % 2 == 0 { 520. } else { 850. };
        vcx.simulate_resize(size(px(wide), px(900.)));
        draw(vcx);
        vcx.executor().advance_clock(Duration::from_millis(150));
        draw(vcx);
        std::thread::sleep(Duration::from_millis(60 + u64::from(step) * 15));
        let middle = bounds(vcx, "browser-live-img").center();
        wheel(vcx, middle, 360.);
        wait_for_title(vcx, &pane, &format!("x1.5 y{}", (step + 1) * 360));
        let mut last = Arc::as_ptr(&frame(vcx, &pane));
        let mut still_since = Instant::now();
        wait_for(vcx, &format!("a whole page after step {step}"), |vcx| {
            let picture = frame(vcx, &pane);
            if std::mem::replace(&mut last, Arc::as_ptr(&picture)) != last {
                still_since = Instant::now();
            }
            let area = picture.size(0);
            let (w, h) = (usize::from(area.width), usize::from(area.height));
            let at = ((h - 1 - h / 100) * w + w * 3 / 10) * 4;
            let pixel = &picture.as_bytes(0).unwrap()[at..at + 3];
            still_since.elapsed() > Duration::from_millis(400)
                && pixel[0] < 60
                && pixel[1] > 140
                && pixel[2] < 60
        });
    }
}

#[gpui::test]
fn the_last_change_after_a_resize_is_always_drawn(cx: &mut TestAppContext) {
    let _chromium = claim_shared_chromium(cx);
    let port = serve(|_, _| {
        html(
            "<!doctype html><title>Resize</title><body style='background:#fff'><script>\
             let wait=70;onresize=()=>{document.body.style.background='#fff';\
             setTimeout(()=>{document.body.style.background='#00c800'},wait);\
             wait=wait<190?wait+10:70}</script></body>",
        )
    });
    let folder = TestTempDir::new("sage-last-change");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, mut vcx) = open_pane(cx, &state, 1);
    let vcx = &mut vcx;
    vcx.simulate_scale_factor_change(1.);
    vcx.simulate_resize(size(px(700.), px(600.)));
    draw(vcx);
    load(vcx, &pane, &format!("http://127.0.0.1:{port}/"));
    wait_for_title(vcx, &pane, "Resize");
    for zoom in [100, 150] {
        if zoom == 150 {
            click(vcx, "browser-menu-trigger");
            click(vcx, "browser-zoom-in");
            click(vcx, "browser-zoom-in");
            vcx.simulate_keystrokes("escape");
        }
        for step in 0..13 {
            let wide = if step % 2 == 0 { 840. } else { 700. };
            vcx.simulate_resize(size(px(wide), px(600.)));
            draw(vcx);
            vcx.executor().advance_clock(Duration::from_millis(150));
            std::thread::sleep(Duration::from_millis(500));
            wait_for(vcx, &format!("zoom {zoom}, step {step}"), |vcx| {
                let picture = frame(vcx, &pane);
                let area = picture.size(0);
                let (w, h) = (usize::from(area.width), usize::from(area.height));
                picture.as_bytes(0).unwrap()[(h / 2 * w + w / 2) * 4 + 2] < 60
            });
        }
    }
}
