use std::io::{self, Read as _, Write as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Entity, Modifiers, Pixels, Point, TestAppContext, VisualTestContext};
use gpui_component::Root;
use sage_gpui_core::browser::{
    BrowserPane, browser_downloads_snapshot, cancel_download, clear_finished_downloads,
    shared_host_is_alive_or_launching,
};
use sage_gpui_core::state::WorkbenchState;

static SHARED_CHROMIUM: Mutex<()> = Mutex::new(());

pub(crate) fn wait_until_chromium_is_gone() {
    let deadline = Instant::now() + Duration::from_secs(10);
    while shared_host_is_alive_or_launching() {
        assert!(Instant::now() < deadline, "Chromium is still there");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// All tabs of a process share one Chromium, one list of downloads and one set of download
/// settings, which every new `WorkbenchState` replaces, so these tests must run one at a time.
pub(crate) fn claim_shared_chromium(cx: &mut TestAppContext) -> MutexGuard<'static, ()> {
    let guard = SHARED_CHROMIUM
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    wait_until_chromium_is_gone();
    for row in browser_downloads_snapshot() {
        cancel_download(row.id);
    }
    clear_finished_downloads();
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    guard
}

pub(crate) fn draw(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
}

pub(crate) fn shown(vcx: &mut VisualTestContext, selector: &'static str) -> bool {
    vcx.debug_bounds(selector).is_some()
}

pub(crate) fn click_at(vcx: &mut VisualTestContext, position: Point<Pixels>) {
    vcx.simulate_click(position, Modifiers::none());
    draw(vcx);
}

pub(crate) fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx.debug_bounds(selector);
    let bounds = bounds.unwrap_or_else(|| panic!("{selector} is not shown"));
    click_at(vcx, bounds.center());
}

pub(crate) fn wait_for(
    vcx: &mut VisualTestContext,
    what: &str,
    mut ready: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        draw(vcx);
        if ready(vcx) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub(crate) fn open_pane(
    cx: &mut TestAppContext,
    state: &Entity<WorkbenchState>,
    tab: u64,
) -> (Entity<BrowserPane>, VisualTestContext) {
    let mut pane = None;
    let window = cx.add_window(|window, cx| {
        let new = cx.new(|cx| BrowserPane::new_for_tab(state.clone(), tab, window, cx));
        pane = Some(new.clone());
        Root::new(new, window, cx)
    });
    let vcx = VisualTestContext::from_window(window.into(), cx);
    (pane.expect("pane"), vcx)
}

pub(crate) fn load(vcx: &mut VisualTestContext, pane: &Entity<BrowserPane>, url: &str) {
    pane.update_in(vcx, |pane, window, cx| {
        pane.load_url(url.to_owned(), window, cx);
    });
}

pub(crate) fn title(vcx: &VisualTestContext, pane: &Entity<BrowserPane>) -> String {
    pane.read_with(vcx, |pane, _| pane.tab_title())
        .unwrap_or_default()
}

pub(crate) fn wait_for_title(
    vcx: &mut VisualTestContext,
    pane: &Entity<BrowserPane>,
    wanted: &str,
) {
    let mut last = String::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    while last != wanted {
        assert!(Instant::now() < deadline, "title {last:?}, not {wanted:?}");
        std::thread::sleep(Duration::from_millis(20));
        draw(vcx);
        last = title(vcx, pane);
    }
}

pub(crate) fn response(headers: &str, body: &str) -> String {
    let length = body.len();
    format!(
        "HTTP/1.1 200 OK\r\n{headers}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
    )
}

pub(crate) fn html(body: &str) -> String {
    response("Content-Type: text/html", body)
}

/// Chromium opens connections it never uses, so every connection gets its own thread.
pub(crate) fn serve(answer: impl Fn(&str, &str) -> String + Send + Sync + 'static) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("address").port();
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let answer = Arc::clone(&answer);
            std::thread::spawn(move || {
                if let Err(error) = answer_one(&mut stream, &*answer) {
                    let _ = writeln!(io::stderr(), "the page's server on port {port}: {error}");
                }
            });
        }
    });
    port
}

/// Closing with unread bytes makes Windows reset the connection, and the browser loses the answer.
fn answer_one(stream: &mut TcpStream, answer: &dyn Fn(&str, &str) -> String) -> io::Result<()> {
    let (mut request, mut part) = (Vec::new(), [0u8; 4096]);
    while !request.windows(4).any(|end| end == b"\r\n\r\n") {
        match stream.read(&mut part)? {
            0 => return Ok(()),
            read => request.extend_from_slice(&part[..read]),
        }
    }
    let request = String::from_utf8_lossy(&request);
    let path = request.split_whitespace().nth(1).unwrap_or("/");
    stream.write_all(answer(path, &request).as_bytes())?;
    stream.shutdown(Shutdown::Write)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    while stream.read(&mut part)? > 0 {}
    Ok(())
}
