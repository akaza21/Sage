//! Bounded coalescing OS-thread worker for one live Chromium CDP session.
//!
//! Capacity-1 `Arc<(Mutex<Slot>, Condvar)>` coalesces 120 Hz scrolls into `pending_scroll_dy`,
//! supersedes unstarted commands, decodes PNGs into `Arc<RenderImage>`, and drops off-thread.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use gpui::SvgRenderer;
use tokio::sync::Notify;

use super::LiveFrame;
use super::chromium::{CdpError, ChromiumSession, FrameSnapshot, InspectedElement};
use super::dom_scripts::AutofillOutcome;
use super::fetch::{self, PreviewState};

const MAX_SCROLL_DY: f64 = 20_000.0;

pub(super) type ViewportSpec = (u32, u32, f64, bool);

pub(super) enum WorkerCommand {
    Navigate(String),
    GoBack,
    GoForward,
    Reload,
    SetViewport(ViewportSpec),
    Click(f64, f64),
    Find(String),
    Inspect(f64, f64),
    Autofill {
        expected_origin: String,
        username: String,
        password: sage_browser::PasswordSecret,
        reply: tokio::sync::oneshot::Sender<Result<AutofillOutcome, String>>,
    },
}

#[derive(Default)]
pub(super) struct WorkerBatch {
    pub frame: Option<(u64, LiveFrame)>,
    pub fallback: Option<(u64, PreviewState, Option<String>)>,
    pub find: Option<(u64, usize)>,
    pub inspect: Option<(u64, Result<InspectedElement, String>)>,
    pub error: Option<(u64, String, bool)>,
    pub closed: bool,
    dirty: bool,
}

#[derive(Default)]
struct Slot {
    pending_scroll_dy: f64,
    scroll_seq: u64,
    pending_cmd: Option<(u64, WorkerCommand)>,
    shutdown: bool,
    finished: bool,
}

#[derive(Clone)]
pub(super) struct WorkerOutbox(Arc<Mutex<WorkerBatch>>, Arc<Notify>);

impl WorkerOutbox {
    fn push(&self, f: impl FnOnce(&mut WorkerBatch)) {
        let mut g = lock(&self.0);
        f(&mut g);
        g.dirty = true;
        drop(g);
        self.1.notify_one();
    }

    pub(super) async fn recv(&self) -> Option<WorkerBatch> {
        loop {
            let b = {
                let mut g = lock(&self.0);
                let closed = g.closed;
                let taken = std::mem::take(&mut *g);
                g.closed = closed;
                taken
            };
            if b.dirty {
                return Some(b);
            }
            if b.closed {
                return None;
            }
            self.1.notified().await;
        }
    }
}

pub(super) struct SessionWorker {
    id: u64,
    shared: Arc<(Mutex<Slot>, Condvar)>,
}

impl Drop for SessionWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl SessionWorker {
    pub(super) fn spawn(
        id: u64,
        seq: u64,
        url: Option<String>,
        vp: ViewportSpec,
        svg: SvgRenderer,
    ) -> Result<(Self, WorkerOutbox), String> {
        let shared = Arc::new((Mutex::new(Slot::default()), Condvar::new()));
        let out = WorkerOutbox(Arc::new(Mutex::default()), Arc::new(Notify::new()));
        let (ts, ctx) = (
            shared.clone(),
            WorkerCtx {
                svg,
                out: out.clone(),
            },
        );
        thread::Builder::new()
            .name("sage-browser-cdp".to_owned())
            .spawn(move || run_worker(seq, url, vp, ts, ctx))
            .map_err(|e| format!("Failed to spawn browser worker thread: {e}"))?;
        Ok((Self { id, shared }, out))
    }

    pub(super) const fn id(&self) -> u64 {
        self.id
    }

    pub(super) fn submit_command(&self, seq: u64, cmd: WorkerCommand) {
        let mut s = lock(&self.shared.0);
        if s.shutdown {
            return;
        }
        use WorkerCommand as C;
        if matches!(cmd, C::Navigate(_) | C::GoBack | C::GoForward | C::Reload) {
            s.pending_scroll_dy = 0.0;
        }
        s.pending_cmd = Some((seq, cmd));
        self.shared.1.notify_one();
    }

    pub(super) fn submit_scroll(&self, nav_seq: u64, dy: f64) {
        if !dy.is_finite() || dy.abs() < 1.0 {
            return;
        }
        let mut s = lock(&self.shared.0);
        if s.shutdown {
            return;
        }
        let sum = if s.scroll_seq == nav_seq {
            s.pending_scroll_dy + dy
        } else {
            s.scroll_seq = nav_seq;
            dy
        };
        s.pending_scroll_dy = sum.clamp(-MAX_SCROLL_DY, MAX_SCROLL_DY);
        self.shared.1.notify_one();
    }

    pub(super) fn shutdown(&self) {
        let mut s = lock(&self.shared.0);
        s.shutdown = true;
        s.pending_cmd = None;
        s.pending_scroll_dy = 0.0;
        self.shared.1.notify_all();
    }

    pub(super) fn shutdown_and_wait(&self, timeout: Duration) {
        self.shutdown();
        let (deadline, cv) = (Instant::now() + timeout, &self.shared.1);
        let mut s = lock(&self.shared.0);
        while !s.finished {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (next, res) = cv.wait_timeout(s, rem).unwrap_or_else(|e| e.into_inner());
            s = next;
            if res.timed_out() {
                break;
            }
        }
    }
}

struct DoneGuard(Arc<(Mutex<Slot>, Condvar)>, WorkerOutbox);

impl Drop for DoneGuard {
    fn drop(&mut self) {
        {
            let mut g = lock(&self.1.0);
            g.closed = true;
        }
        self.1.1.notify_one();
        lock(&self.0.0).finished = true;
        self.0.1.notify_all();
    }
}

struct WorkerCtx {
    svg: SvgRenderer,
    out: WorkerOutbox,
}

impl WorkerCtx {
    fn ok(&self, f: impl FnOnce(&mut WorkerBatch)) -> bool {
        self.out.push(f);
        true
    }

    fn err(&self, seq: u64, err: CdpError) -> bool {
        let dead = err.is_transport();
        self.out
            .push(|b| b.error = Some((seq, err.into_message(), dead)));
        !dead
    }

    fn frame(&self, seq: u64, res: Result<FrameSnapshot, CdpError>) -> bool {
        let snap = match res {
            Ok(s) => s,
            Err(err) => return self.err(seq, err),
        };
        match LiveFrame::decode(snap, &self.svg) {
            Ok(frame) => self.ok(|b| b.frame = Some((seq, frame))),
            Err(msg) => self.ok(|b| b.error = Some((seq, msg, false))),
        }
    }

    fn run(&self, s: &mut ChromiumSession, seq: u64, cmd: WorkerCommand) -> bool {
        use WorkerCommand as C;
        match cmd {
            C::Navigate(url) => match s.navigate(&url) {
                Ok(snap) => self.frame(seq, Ok(snap)),
                Err(e) if e.is_transport() => self.err(seq, e),
                Err(e) => {
                    let st = fetch::fetch_preview(&url);
                    self.ok(|b| b.fallback = Some((seq, st, Some(e.into_message()))))
                }
            },
            C::GoBack => self.frame(seq, s.go_back()),
            C::GoForward => self.frame(seq, s.go_forward()),
            C::Reload => self.frame(seq, s.reload()),
            C::SetViewport((w, h, sc, m)) => self.frame(seq, s.set_viewport(w, h, sc, m)),
            C::Click(x, y) => self.frame(seq, s.click_at(x, y)),
            C::Find(q) => match s.find_in_page(&q) {
                Ok(n) => self.ok(|b| b.find = Some((seq, n))),
                Err(e) if e.is_transport() => self.err(seq, e),
                Err(_) => true,
            },
            C::Inspect(x, y) => match s.inspect_at(x, y) {
                Ok(el) => self.ok(|b| b.inspect = Some((seq, Ok(el)))),
                Err(e) if e.is_transport() => self.err(seq, e),
                Err(e) => self.ok(|b| b.inspect = Some((seq, Err(e.into_message())))),
            },
            C::Autofill {
                expected_origin,
                username,
                password,
                reply,
            } => match s.autofill_credentials(&expected_origin, &username, &password) {
                Ok((outcome, snap)) => {
                    let _ = reply.send(Ok(outcome));
                    match snap {
                        Some(frame) => self.frame(seq, Ok(frame)),
                        None => true,
                    }
                }
                Err(e) if e.is_transport() => {
                    let _ = reply.send(Err(e.clone().into_message()));
                    self.err(seq, e)
                }
                Err(e) => {
                    let _ = reply.send(Err(e.into_message()));
                    true
                }
            },
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn run_worker(
    seq: u64,
    url: Option<String>,
    (w, h, sc, m): ViewportSpec,
    shared: Arc<(Mutex<Slot>, Condvar)>,
    ctx: WorkerCtx,
) {
    let _guard = DoneGuard(shared.clone(), ctx.out.clone());
    let mut session = match ChromiumSession::launch(w, h, sc, m) {
        Ok(s) => s,
        Err(err) => {
            if let Some(u) = url {
                let st = fetch::fetch_preview(&u);
                ctx.out.push(|b| b.fallback = Some((seq, st, Some(err))));
            } else {
                ctx.out.push(|b| b.error = Some((seq, err, true)));
            }
            return;
        }
    };
    if lock(&shared.0).shutdown {
        return;
    }
    let alive = match url {
        Some(u) => ctx.run(&mut session, seq, WorkerCommand::Navigate(u)),
        None => ctx.frame(seq, session.capture_frame()),
    };
    if !alive {
        return;
    }
    loop {
        let mut s = lock(&shared.0);
        while !s.shutdown && s.pending_cmd.is_none() && s.pending_scroll_dy.abs() < 1.0 {
            s = shared.1.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        if s.shutdown {
            break;
        }
        let next = s.pending_cmd.take();
        let scroll = next.is_none().then(|| {
            (
                s.scroll_seq,
                std::mem::replace(&mut s.pending_scroll_dy, 0.0),
            )
        });
        drop(s);
        let ok = match next {
            Some((sq, cmd)) => ctx.run(&mut session, sq, cmd),
            None => scroll.is_none_or(|(sq, dy)| ctx.frame(sq, session.scroll_by(dy))),
        };
        if !ok {
            break;
        }
    }
}
