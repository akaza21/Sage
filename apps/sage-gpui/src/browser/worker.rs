//! Bounded OS-thread worker for one live Chromium CDP session.
//!
//! Coalesces 120 Hz scrolls with pointer coordinates and `dx`/`dy`, queues non-overwritable
//! commands (`Autofill`, `Key`, `Click`) in a bounded deque, streams live screencast frames
//! while visible, decodes frames into `Arc<RenderImage>`, and drops off-thread.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use gpui::SvgRenderer;

use super::LiveFrame;
use super::cdp_input::{ScrollPending, dispatch_key, insert_text};
use super::chromium::{CdpError, ChromiumSession, FrameSnapshot};
use super::fetch;
pub(super) use super::warm_start::{
    StartMode, ViewportSpec, WorkerBatch, WorkerCommand, WorkerLaunch, WorkerOutbox,
};

const MAX_QUEUED_CMDS: usize = 64;
const SCREENCAST_POLL_MS: u64 = 33;

#[derive(Default)]
struct Slot {
    pending_scroll: ScrollPending,
    pending_cmds: VecDeque<(u64, WorkerCommand)>,
    shutdown: bool,
    finished: bool,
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
    pub(super) fn spawn(launch: WorkerLaunch) -> Result<(Self, WorkerOutbox), String> {
        let shared = Arc::new((Mutex::new(Slot::default()), Condvar::new()));
        let out = WorkerOutbox::new();
        let ts = shared.clone();
        let id = launch.id;
        let ctx = WorkerCtx {
            svg: launch.svg.clone(),
            out: out.clone(),
            is_sandbox: launch.sandbox.is_some(),
        };
        thread::Builder::new()
            .name("sage-browser-cdp".to_owned())
            .spawn(move || run_worker(launch, ts, ctx))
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
        if matches!(&cmd, C::Navigate(_) | C::GoBack | C::GoForward | C::Reload) {
            (s.pending_scroll.dx, s.pending_scroll.dy) = (0.0, 0.0);
            s.pending_cmds.retain(|(_, e)| {
                matches!(
                    e,
                    C::Autofill { .. }
                        | C::SetScreencast(_)
                        | C::SetViewport(_)
                        | C::SetColorScheme(_)
                )
            });
        } else if matches!(
            &cmd,
            C::SetViewport(_)
                | C::SetColorScheme(_)
                | C::Find(_)
                | C::SetScreencast(_)
                | C::SetFrozen(_)
                | C::SetMuted(_)
        ) {
            let tag = std::mem::discriminant(&cmd);
            s.pending_cmds
                .retain(|(_, c)| std::mem::discriminant(c) != tag);
        }
        if let Some(pos) = (s.pending_cmds.len() >= MAX_QUEUED_CMDS)
            .then(|| {
                s.pending_cmds
                    .iter()
                    .position(|(_, c)| !matches!(c, C::Autofill { .. } | C::SetScreencast(_)))
            })
            .flatten()
        {
            s.pending_cmds.remove(pos);
        }
        s.pending_cmds.push_back((seq, cmd));
        self.shared.1.notify_one();
    }

    pub(super) fn submit_scroll(&self, nav_seq: u64, x: f64, y: f64, dx: f64, dy: f64) {
        let mut s = lock(&self.shared.0);
        if !s.shutdown && s.pending_scroll.push(nav_seq, x, y, dx, dy) {
            self.shared.1.notify_one();
        }
    }

    pub(super) fn shutdown(&self) {
        let mut s = lock(&self.shared.0);
        (s.shutdown, s.pending_scroll) = (true, ScrollPending::default());
        s.pending_cmds.clear();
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
        self.1.mark_closed();
        lock(&self.0.0).finished = true;
        self.0.1.notify_all();
    }
}

struct WorkerCtx {
    svg: SvgRenderer,
    out: WorkerOutbox,
    is_sandbox: bool,
}

impl WorkerCtx {
    fn ok(&self, f: impl FnOnce(&mut WorkerBatch)) -> bool {
        self.out.push(f);
        true
    }

    fn err(&self, seq: u64, err: CdpError, is_navigation: bool) -> bool {
        let dead = err.is_transport();
        self.out
            .push(|b| b.error = Some((seq, err.into_message(), dead, is_navigation)));
        !dead
    }

    fn frame(&self, seq: u64, res: Result<FrameSnapshot, CdpError>, is_navigation: bool) -> bool {
        match res.map(|snap| LiveFrame::decode(snap, &self.svg)) {
            Ok(Ok(frame)) => self.ok(|b| b.frame = Some((seq, frame))),
            Ok(Err(msg)) => self.ok(|b| b.error = Some((seq, msg, false, is_navigation))),
            Err(err) => self.err(seq, err, is_navigation),
        }
    }

    fn unit(&self, seq: u64, res: Result<(), CdpError>) -> bool {
        match res {
            Err(e) if e.is_transport() => self.err(seq, e, false),
            _ => true,
        }
    }

    fn run(
        &self,
        s: &mut ChromiumSession,
        seq: u64,
        cmd: WorkerCommand,
        screencast_enabled: &mut bool,
        frozen: &mut bool,
    ) -> bool {
        use WorkerCommand as C;
        let is_nav = matches!(&cmd, C::Navigate(_) | C::GoBack | C::GoForward | C::Reload);
        let err = match cmd {
            C::Navigate(url) => match s.navigate(&url) {
                Ok(snap) => return self.frame(seq, Ok(snap), true),
                Err(e) if e.is_transport() || self.is_sandbox => e,
                Err(e) => {
                    let st = fetch::fetch_preview(&url);
                    return self.ok(|b| b.fallback = Some((seq, st, Some(e.into_message()))));
                }
            },
            C::CaptureFrame => return self.frame(seq, s.capture_frame(), false),
            C::GoBack => return self.frame(seq, s.go_back(), true),
            C::GoForward => return self.frame(seq, s.go_forward(), true),
            C::Reload => return self.frame(seq, s.reload(), true),
            C::StopLoading => return self.unit(seq, s.stop_loading()),
            C::SetViewport((w, h, sc, m)) => {
                return self.frame(seq, s.set_viewport(w, h, sc, m), false);
            }
            C::SetColorScheme(dark) => return self.frame(seq, s.set_color_scheme(dark), false),
            C::Click(x, y) => return self.frame(seq, s.click_at(x, y), false),
            C::OpenLinkAt(x, y) => match s.link_url_at(x, y) {
                Ok(Some(url)) => {
                    return self.ok(|b| {
                        if b.new_tab_urls.len() < 4 {
                            b.new_tab_urls.push(url);
                        }
                    });
                }
                Err(e) if e.is_transport() => e,
                _ => return true,
            },
            C::Key(spec) => return self.frame(seq, dispatch_key(s, &spec), false),
            C::InsertText(text) => return self.frame(seq, insert_text(s, &text), false),
            C::Find(q) => match s.find_in_page(&q) {
                Ok(n) => return self.ok(|b| b.find = Some((seq, n))),
                Err(e) if e.is_transport() => e,
                _ => return true,
            },
            C::Inspect { x, y, chat_key } => match s.inspect_at(x, y) {
                Ok(el) => return self.ok(|b| b.inspect = Some((seq, chat_key, Ok(el)))),
                Err(e) if e.is_transport() => e,
                Err(e) => {
                    return self.ok(|b| b.inspect = Some((seq, chat_key, Err(e.into_message()))));
                }
            },
            C::SetScreencast(enable) => {
                *screencast_enabled = enable;
                let res = if enable {
                    s.start_screencast()
                } else {
                    s.stop_screencast()
                };
                return self.unit(seq, res);
            }
            C::SetFrozen(next_frozen) => {
                *frozen = next_frozen;
                if next_frozen {
                    *screencast_enabled = false;
                }
                return self.unit(seq, s.set_frozen(next_frozen));
            }
            C::SetMuted(muted) => {
                if muted {
                    let _ = self.ok(|b| b.audible = Some(false));
                }
                return self.unit(seq, s.set_muted(muted));
            }
            C::Autofill {
                expected_origin,
                username,
                password,
                reply,
            } => match s.autofill_credentials(&expected_origin, &username, &password) {
                Ok((outcome, snap)) => {
                    let _ = reply.send(Ok(outcome));
                    return snap.is_none_or(|frame| self.frame(seq, Ok(frame), false));
                }
                Err(e) => {
                    let dead = e.is_transport();
                    let _ = reply.send(Err(e.clone().into_message()));
                    if dead { e } else { return true }
                }
            },
        };
        self.err(seq, err, is_nav)
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn report_launch_err(seq: u64, mode: StartMode, err: String, slot: &Mutex<Slot>, ctx: &WorkerCtx) {
    let target = match mode {
        StartMode::Navigate(u) => Some((seq, Some(u))),
        StartMode::WarmStandby => {
            lock(slot)
                .pending_cmds
                .iter()
                .rev()
                .find_map(|(sq, c)| match c {
                    WorkerCommand::Navigate(u) => Some((*sq, Some(u.clone()))),
                    WorkerCommand::CaptureFrame => Some((*sq, None)),
                    _ => None,
                })
        }
    };
    let Some((sq, url)) = target else { return };
    if let Some(u) = url
        && !ctx.is_sandbox
    {
        let st = fetch::fetch_preview(&u);
        ctx.out.push(|b| b.fallback = Some((sq, st, Some(err))));
    } else {
        ctx.out.push(|b| b.error = Some((sq, err, true, true)));
    }
}

fn run_worker(launch: WorkerLaunch, shared: Arc<(Mutex<Slot>, Condvar)>, ctx: WorkerCtx) {
    let _guard = DoneGuard(shared.clone(), ctx.out.clone());
    let (w, h, sc, m) = launch.viewport;
    let (mut screencast_enabled, mut frozen, is_sandbox) =
        (launch.visible, false, launch.sandbox.is_some());
    let mut session = match ChromiumSession::launch(
        w,
        h,
        sc,
        m,
        launch.dark_mode,
        launch.sandbox,
        launch.persistent_profile_dir.as_deref(),
    ) {
        Ok(s) => s,
        Err(err) => {
            report_launch_err(launch.seq, launch.mode, err, &shared.0, &ctx);
            return;
        }
    };
    if session.ephemeral_profile_fallback {
        ctx.out.push(|b| b.ephemeral_profile_warning = true);
    }
    let mut last_audible = false;
    let mut last_audio_poll = Instant::now();
    if lock(&shared.0).shutdown {
        return;
    }
    let alive = match launch.mode {
        StartMode::Navigate(u) => ctx.run(
            &mut session,
            launch.seq,
            WorkerCommand::Navigate(u),
            &mut screencast_enabled,
            &mut frozen,
        ),
        StartMode::WarmStandby => {
            screencast_enabled = false;
            ctx.ok(|b| b.warm_ready = true)
        }
    };
    if !alive {
        return;
    }
    if screencast_enabled {
        let _ = session.start_screencast();
    }
    loop {
        let mut s = lock(&shared.0);
        if !screencast_enabled {
            if frozen || is_sandbox {
                while !s.shutdown && s.pending_cmds.is_empty() && !s.pending_scroll.has_motion() {
                    s = shared.1.wait(s).unwrap_or_else(|e| e.into_inner());
                }
            } else if !s.shutdown && s.pending_cmds.is_empty() && !s.pending_scroll.has_motion() {
                let wait = Duration::from_secs(1)
                    .saturating_sub(last_audio_poll.elapsed())
                    .max(Duration::from_millis(50));
                s = shared
                    .1
                    .wait_timeout(s, wait)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
        }
        if s.shutdown {
            break;
        }
        let next = s.pending_cmds.pop_front();
        let scroll = next.is_none().then(|| s.pending_scroll.take()).flatten();
        drop(s);
        let ok = if let Some((sq, cmd)) = next {
            ctx.run(&mut session, sq, cmd, &mut screencast_enabled, &mut frozen)
        } else if let Some((sq, x, y, dx, dy)) = scroll {
            ctx.frame(sq, session.scroll_at(x, y, dx, dy), false)
        } else if screencast_enabled {
            match session.poll_screencast_frame(Duration::from_millis(SCREENCAST_POLL_MS)) {
                Ok(Some(snap)) => ctx.frame(0, Ok(snap), false),
                Err(err) if err.is_transport() => ctx.err(0, err, false),
                _ => true,
            }
        } else {
            true
        };
        let opened = session.drain_new_tab_urls();
        if !opened.is_empty() {
            ctx.out.push(|b| {
                for url in opened {
                    if b.new_tab_urls.len() < 4 {
                        b.new_tab_urls.push(url);
                    }
                }
            });
        }
        if !is_sandbox && !frozen && last_audio_poll.elapsed() >= Duration::from_secs(1) {
            last_audio_poll = Instant::now();
            if let Ok(audible) = session.poll_media_audible()
                && audible != last_audible
            {
                last_audible = audible;
                ctx.out.push(|b| b.audible = Some(audible));
            }
        }
        if !ok {
            break;
        }
    }
}
