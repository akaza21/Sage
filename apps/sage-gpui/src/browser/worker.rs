//! Bounded OS-thread worker for one live Chromium CDP session.
//!
//! Coalesces 120 Hz scrolls with pointer coordinates and `dx`/`dy`, queues non-overwritable
//! commands (`Autofill`, `Key`, `Click`) in a bounded deque, streams live screencast frames
//! while visible, decodes frames into `Arc<RenderImage>`, and drops off-thread.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::cdp_input::ScrollPending;
use super::cdp_pipe::{CdpError, CdpPipeBus};
use super::chromium::ChromiumSession;
use super::preview_fallback::{BrowserNavError, LaunchError};
pub(super) use super::warm_start::{
    StartMode, ViewportSpec, WorkerBatch, WorkerCommand, WorkerLaunch, WorkerOutbox,
};
use super::worker_dispatch::WorkerCtx;
use super::worker_queue::enqueue_worker_command;
use sage_core::sync::lock;

type LiveBusSlot = Arc<Mutex<Option<(Arc<CdpPipeBus>, String)>>>;

const SCREENCAST_POLL_MS: u64 = 500;

#[derive(Default)]
struct Slot {
    pending_scroll: ScrollPending,
    pending_cmds: VecDeque<(u64, WorkerCommand)>,
    shutdown: bool,
    finished: bool,
}

impl Slot {
    fn is_idle(&self) -> bool {
        !self.shutdown && self.pending_cmds.is_empty() && !self.pending_scroll.has_motion()
    }
}

pub(super) struct SessionWorker {
    id: u64,
    proxy_socks5_port: Option<u16>,
    shared: Arc<(Mutex<Slot>, Condvar)>,
    bus_slot: LiveBusSlot,
    out: WorkerOutbox,
}

impl Drop for SessionWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl SessionWorker {
    pub(super) fn spawn(launch: WorkerLaunch) -> Result<(Self, WorkerOutbox), String> {
        let shared = Arc::new((Mutex::new(Slot::default()), Condvar::new()));
        let bus_slot: LiveBusSlot = Arc::new(Mutex::new(None));
        let out = WorkerOutbox::new();
        let (ts, bs) = (shared.clone(), bus_slot.clone());
        let id = launch.id;
        let proxy_socks5_port = launch.proxy_socks5_port;
        let ctx = WorkerCtx {
            svg: launch.svg.clone(),
            out: out.clone(),
            is_sandbox: launch.sandbox.is_some(),
            screencast_enabled: launch.visible,
            frozen: false,
            screencast_failures: 0,
            screencast_retry_at: None,
            started_nav: None,
        };
        thread::Builder::new()
            .name("sage-browser-cdp".to_owned())
            .spawn(move || run_worker(launch, ts, bs, ctx))
            .map_err(|e| format!("Failed to spawn browser worker thread: {e}"))?;
        Ok((
            Self {
                id,
                proxy_socks5_port,
                shared,
                bus_slot,
                out: out.clone(),
            },
            out,
        ))
    }

    pub(super) const fn id(&self) -> u64 {
        self.id
    }

    pub(super) const fn proxy_socks5_port(&self) -> Option<u16> {
        self.proxy_socks5_port
    }

    pub(super) fn live_bus_and_session(&self) -> Option<(Arc<CdpPipeBus>, String)> {
        lock(&self.bus_slot).clone()
    }

    fn wake(&self) {
        self.shared.1.notify_all();
        if let Some((bus, sid)) = lock(&self.bus_slot).clone() {
            bus.wake_session(&sid);
        }
    }

    /// Sends `Page.stopLoading` directly over the live CDP pipe without waiting behind an
    /// in-flight 30 s `Page.navigate` RPC on the worker thread (`P3-10`).
    pub(super) fn stop_loading_immediately(&self) {
        if let Some((bus, sid)) = lock(&self.bus_slot).clone() {
            let _ = bus.send_command_async(Some(&sid), "Page.stopLoading", serde_json::json!({}));
        }
    }

    pub(super) fn submit_command(&self, seq: u64, cmd: WorkerCommand) {
        let mut s = lock(&self.shared.0);
        if s.shutdown {
            return;
        }
        let s_ref = &mut *s;
        enqueue_worker_command(&mut s_ref.pending_cmds, &mut s_ref.pending_scroll, seq, cmd);
        drop(s);
        self.wake();
    }

    pub(super) fn submit_scroll(&self, nav_seq: u64, x: f64, y: f64, dx: f64, dy: f64) {
        let mut s = lock(&self.shared.0);
        if !s.shutdown && s.pending_scroll.push(nav_seq, x, y, dx, dy) {
            drop(s);
            self.wake();
        }
    }

    pub(super) fn shutdown(&self) {
        self.out.mark_closed();
        self.leave_page();
        let mut s = lock(&self.shared.0);
        (s.shutdown, s.pending_scroll) = (true, ScrollPending::default());
        s.pending_cmds.clear();
        drop(s);
        self.wake();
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

struct DoneGuard(Arc<(Mutex<Slot>, Condvar)>, LiveBusSlot, WorkerOutbox);

fn extend_capped<T>(dst: &mut Vec<T>, cap: usize, src: Vec<T>) {
    dst.extend(src.into_iter().take(cap.saturating_sub(dst.len())));
}

impl Drop for DoneGuard {
    fn drop(&mut self) {
        *lock(&self.1) = None;
        self.2.mark_closed();
        lock(&self.0.0).finished = true;
        self.0.1.notify_all();
    }
}

fn report_launch_err(
    seq: u64,
    mode: StartMode,
    err: LaunchError,
    slot: &Mutex<Slot>,
    ctx: &WorkerCtx,
) {
    let target = match mode {
        StartMode::Navigate(u) => Some((seq, Some(u))),
        StartMode::AdoptPopup(h) => Some((seq, h.initial_url())),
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
        let nav_err = match err {
            LaunchError::NoBrowserEngine => BrowserNavError::no_browser_engine(&u),
            LaunchError::Failed(msg) => BrowserNavError::classify(&u, &msg),
        };
        ctx.out.push(|b| b.nav_error = Some((sq, nav_err)));
    } else {
        ctx.out
            .push(|b| b.error = Some((sq, err.into_message(), true, true)));
    }
}

fn run_worker(
    launch: WorkerLaunch,
    shared: Arc<(Mutex<Slot>, Condvar)>,
    bus_slot: LiveBusSlot,
    mut ctx: WorkerCtx,
) {
    let _guard = DoneGuard(shared.clone(), bus_slot.clone(), ctx.out.clone());
    let (mode, session_res) = match launch.mode {
        StartMode::AdoptPopup(handle) => {
            let initial_url = handle.initial_url().unwrap_or_default();
            let res = ChromiumSession::attach_adopted(
                handle,
                launch.viewport,
                launch.dark_mode,
                ctx.out.clone(),
            )
            .map_err(LaunchError::Failed);
            (StartMode::Navigate(initial_url), res.map(|s| (s, true)))
        }
        other => {
            let res = ChromiumSession::launch(
                launch.viewport,
                launch.dark_mode,
                launch.sandbox,
                launch.persistent_profile_dir.as_deref(),
                launch.proxy_socks5_port,
                ctx.out.clone(),
            );
            (other, res.map(|s| (s, false)))
        }
    };
    let (mut session, is_adopted_popup) = match session_res {
        Ok(pair) => pair,
        Err(err) => {
            report_launch_err(launch.seq, mode, err, &shared.0, &ctx);
            return;
        }
    };
    session.capture_count = launch.capture_count;
    *lock(&bus_slot) = Some((Arc::clone(&session.bus), session.session_id.clone()));
    if session.ephemeral_profile_fallback {
        ctx.out.push(|b| b.ephemeral_profile_warning = true);
    }
    let mut last_audible = false;
    let mut last_audio_poll = Instant::now();
    let mut last_dl_rev = super::downloads::downloads_revision();
    if lock(&shared.0).shutdown {
        return;
    }
    let alive = if is_adopted_popup {
        session.wait_for_ready();
        session.drain_and_process_events();
        let page = session.capture_frame();
        ctx.arrived(&session, launch.seq, page)
    } else if let StartMode::Navigate(u) = mode {
        ctx.run(&mut session, launch.seq, WorkerCommand::Navigate(u))
    } else {
        ctx.screencast_enabled = false;
        ctx.ok(|b| b.warm_ready = true)
    };
    if !alive {
        return;
    }
    loop {
        let mut s = lock(&shared.0);
        if let Some(due) = session.input_frame_due {
            let wait = due.saturating_duration_since(Instant::now());
            s = shared
                .1
                .wait_timeout_while(s, wait, |slot| slot.is_idle())
                .unwrap_or_else(|e| e.into_inner())
                .0;
        } else if !ctx.screencast_enabled {
            while s.is_idle() {
                if let Some(wait) = ctx.answer_poll(&session) {
                    s = shared
                        .1
                        .wait_timeout(s, wait)
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                    break;
                } else if ctx.frozen || ctx.is_sandbox {
                    s = shared.1.wait(s).unwrap_or_else(|e| e.into_inner());
                } else {
                    let audio_wait = Duration::from_secs(1)
                        .saturating_sub(last_audio_poll.elapsed())
                        .max(Duration::from_millis(50));
                    let wait = session.clamp_title_wait(audio_wait);
                    s = shared
                        .1
                        .wait_timeout(s, wait)
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                    break;
                }
            }
        }
        if s.shutdown {
            break;
        }
        let next = s.pending_cmds.pop_front();
        let scroll = next.is_none().then(|| s.pending_scroll.take()).flatten();
        drop(s);
        let ok = if !ctx.finish_started_navigation(&mut session) {
            false
        } else if let Some((sq, cmd)) = next {
            ctx.run(&mut session, sq, cmd)
        } else if let Some((sq, x, y, dx, dy)) = scroll {
            match session.scroll_at(x, y, dx, dy) {
                Ok(Some(snap)) => ctx.frame(sq, Ok(snap), false),
                Ok(None) => true,
                Err(err) => {
                    if matches!(err, CdpError::Timeout(_)) {
                        lock(&shared.0).pending_scroll.take();
                    }
                    ctx.err(sq, err, false)
                }
            }
        } else if session.input_frame_due.take().is_some() && !ctx.frozen {
            let frame = session.capture_frame_with_timeout(super::cdp_pipe::INPUT_TIMEOUT);
            session.read_title_again_soon();
            ctx.frame(0, frame, false)
        } else if ctx.screencast_enabled {
            ctx.ensure_screencast(&mut session);
            let poll_wait = ctx.answer_poll(&session).unwrap_or_else(|| {
                session.clamp_title_wait(Duration::from_millis(SCREENCAST_POLL_MS))
            });
            match session.poll_screencast_frame(poll_wait) {
                Ok(Some(snap)) => ctx.frame(0, Ok(snap), false),
                Err(err) if err.is_transport() => ctx.err(0, err, false),
                _ => true,
            }
        } else {
            true
        };
        if session.target_closed_by_page() {
            ctx.out.push(|b| b.page_closed_tab = true);
            break;
        }
        let adopted = session.drain_adopted_popups();
        if !adopted.is_empty() {
            ctx.out
                .push(|b| extend_capped(&mut b.adopted_popups, 4, adopted));
        }
        if !ctx.frozen
            && let Some(meta) = session.take_nav_meta_update()
        {
            ctx.out.push(|b| b.nav_meta = Some(meta));
        }
        if !ctx.is_sandbox && !ctx.frozen {
            let console_evs = session.take_console_events();
            if !console_evs.is_empty() {
                ctx.out
                    .push(|b| extend_capped(&mut b.console_events, 64, console_evs));
            }
            let cur_dl_rev = super::downloads::downloads_revision();
            if cur_dl_rev != last_dl_rev {
                last_dl_rev = cur_dl_rev;
                ctx.out.push(|b| b.downloads_rev = Some(cur_dl_rev));
            }
            if ctx.started_nav.is_none()
                && let Some(loading) = session.audio.main_frame_loading.take()
            {
                ctx.out.push(|b| b.main_frame_loading = Some(loading));
            }
            if let Some(fav_url) = session.audio.favicon_pending_url.take()
                && let Some(capture) = session.prepare_favicon_capture(&fav_url)
            {
                let out = ctx.out.clone();
                let _ = thread::Builder::new()
                    .name("sage-favicon".into())
                    .spawn(move || {
                        let params = serde_json::json!({
                            "expression": super::favicons::FAVICON_CAPTURE_JS,
                            "awaitPromise": true, "returnByValue": true,
                        });
                        let res = capture.bus.send_command_timeout(
                            Some(&capture.session_id),
                            "Runtime.evaluate",
                            params,
                            Duration::from_secs(3),
                        );
                        capture
                            .in_flight
                            .store(false, std::sync::atomic::Ordering::Release);
                        if let Ok(val) = res
                            && let Some(u) = val
                                .pointer("/result/value")
                                .and_then(serde_json::Value::as_str)
                            && let Some(png) = super::favicons::decode_admitted_favicon_data_url(u)
                        {
                            capture
                                .found
                                .store(true, std::sync::atomic::Ordering::Release);
                            out.push(|b| b.favicon = Some((capture.origin, png)));
                        }
                    });
            }
            if last_audio_poll.elapsed() >= Duration::from_secs(1) {
                last_audio_poll = Instant::now();
                session.audio.title_dirty = true;
                if let Ok(audible) =
                    session
                        .audio
                        .poll_audible(&session.bus, &session.session_id, ctx.is_sandbox)
                    && audible != last_audible
                {
                    last_audible = audible;
                    ctx.out.push(|b| b.audible = Some(audible));
                }
            }
        }
        if !ok || !ctx.follow_picker(&mut session) {
            break;
        }
    }
}
