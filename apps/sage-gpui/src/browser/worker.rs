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
use super::cdp_wire::lock;
use super::chromium::ChromiumSession;
use super::preview_fallback::{BrowserNavError, LaunchError};
pub(super) use super::warm_start::{
    StartMode, ViewportSpec, WorkerBatch, WorkerCommand, WorkerLaunch, WorkerOutbox,
};
use super::worker_dispatch::WorkerCtx;

type LiveBusSlot = Arc<Mutex<Option<(Arc<CdpPipeBus>, String)>>>;

const MAX_QUEUED_CMDS: usize = 64;
const SCREENCAST_POLL_MS: u64 = 16;
const SCREENCAST_RETRY_BACKOFF: Duration = Duration::from_secs(2);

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
    bus_slot: LiveBusSlot,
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
        let ts = shared.clone();
        let bs = bus_slot.clone();
        let id = launch.id;
        let ctx = WorkerCtx {
            svg: launch.svg.clone(),
            out: out.clone(),
            is_sandbox: launch.sandbox.is_some(),
        };
        thread::Builder::new()
            .name("sage-browser-cdp".to_owned())
            .spawn(move || run_worker(launch, ts, bs, ctx))
            .map_err(|e| format!("Failed to spawn browser worker thread: {e}"))?;
        Ok((
            Self {
                id,
                shared,
                bus_slot,
            },
            out,
        ))
    }

    pub(super) const fn id(&self) -> u64 {
        self.id
    }

    /// Sends `Page.stopLoading` directly over the live CDP pipe without waiting behind an
    /// in-flight 30 s `Page.navigate` RPC on the worker thread (`P3-10`).
    pub(super) fn stop_loading_immediately(&self) {
        let active = lock(&self.bus_slot).clone();
        if let Some((bus, sid)) = active {
            let _ = bus.send_command_async(Some(&sid), "Page.stopLoading", serde_json::json!({}));
        }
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
            C::CommentPickElement { .. } | C::CommentPickArea { .. }
        ) {
            s.pending_cmds
                .retain(|(_, c)| !matches!(c, C::CommentHover(_, _)));
        } else if matches!(
            &cmd,
            C::SetViewport(_)
                | C::SetColorScheme(_)
                | C::Find { step: 0, .. }
                | C::ClearFind
                | C::SetScreencast(_)
                | C::SetFrozen(_)
                | C::SetMuted(_)
                | C::CommentHover(_, _)
                | C::SetConsoleSubscribed(_)
        ) {
            let tag = std::mem::discriminant(&cmd);
            s.pending_cmds
                .retain(|(_, c)| std::mem::discriminant(c) != tag);
        }
        if s.pending_cmds.len() >= MAX_QUEUED_CMDS
            && let Some(pos) = s
                .pending_cmds
                .iter()
                .position(|(_, c)| !matches!(c, C::Autofill { .. } | C::SetScreencast(_)))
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

struct DoneGuard(Arc<(Mutex<Slot>, Condvar)>, LiveBusSlot, WorkerOutbox);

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
    ctx: WorkerCtx,
) {
    let _guard = DoneGuard(shared.clone(), bus_slot.clone(), ctx.out.clone());
    let (mut screencast_enabled, mut frozen, is_sandbox) =
        (launch.visible, false, launch.sandbox.is_some());
    let (mode, session_res) = match launch.mode {
        StartMode::AdoptPopup(handle) => {
            let initial_url = handle.initial_url();
            let res = ChromiumSession::attach_adopted(handle, launch.viewport, launch.dark_mode)
                .map_err(LaunchError::Failed);
            (
                StartMode::Navigate(initial_url.unwrap_or_default()),
                res.map(|s| (s, true)),
            )
        }
        other => {
            let res = ChromiumSession::launch(
                launch.viewport,
                launch.dark_mode,
                launch.sandbox,
                launch.persistent_profile_dir.as_deref(),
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
    *lock(&bus_slot) = Some((Arc::clone(&session.bus), session.session_id.clone()));
    if session.ephemeral_profile_fallback {
        ctx.out.push(|b| b.ephemeral_profile_warning = true);
    }
    let mut last_audible = false;
    let mut last_audio_poll = Instant::now();
    let mut last_dl_rev = super::downloads::downloads_revision();
    let mut screencast_retry_at: Option<Instant> = None;
    let mut screencast_failures: u8 = 0;
    if lock(&shared.0).shutdown {
        return;
    }
    let alive = if is_adopted_popup {
        session.wait_for_ready();
        session.drain_and_process_events();
        ctx.frame(launch.seq, session.capture_frame(), true)
    } else if let StartMode::Navigate(u) = mode {
        ctx.run(
            &mut session,
            launch.seq,
            WorkerCommand::Navigate(u),
            &mut screencast_enabled,
            &mut frozen,
        )
    } else {
        screencast_enabled = false;
        ctx.ok(|b| b.warm_ready = true)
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
        } else if screencast_enabled {
            if !session.screencast_active
                && screencast_failures < 2
                && screencast_retry_at.is_none_or(|t| Instant::now() >= t)
            {
                match session.start_screencast() {
                    Ok(()) => (screencast_failures, screencast_retry_at) = (0, None),
                    Err(err) => {
                        screencast_failures += 1;
                        screencast_retry_at = Some(Instant::now() + SCREENCAST_RETRY_BACKOFF);
                        tracing::warn!(error = %err.into_message(), "Page.startScreencast retry failed");
                    }
                }
            }
            match session.poll_screencast_frame(Duration::from_millis(SCREENCAST_POLL_MS)) {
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
            ctx.out.push(|b| {
                let cap = 4usize.saturating_sub(b.adopted_popups.len());
                b.adopted_popups.extend(adopted.into_iter().take(cap));
            });
        }
        // P2-6: update nav metadata from events without screenshots, and run favicon capture
        // on a detached background thread so worker input commands never block.
        if !is_sandbox && !frozen {
            let console_evs = session.take_console_events();
            if !console_evs.is_empty() {
                ctx.out.push(|b| {
                    let cap = 64usize.saturating_sub(b.console_events.len());
                    b.console_events.extend(console_evs.into_iter().take(cap));
                });
            }
            let cur_dl_rev = super::downloads::downloads_revision();
            if cur_dl_rev != last_dl_rev {
                last_dl_rev = cur_dl_rev;
                ctx.out.push(|b| b.downloads_rev = Some(cur_dl_rev));
            }
            if let Some(meta) = session.take_nav_meta_update() {
                ctx.out.push(|b| b.nav_meta = Some(meta));
            }
            if let Some(loading) = session.audio.main_frame_loading.take() {
                ctx.out.push(|b| b.main_frame_loading = Some(loading));
            }
            if let Some(fav_url) = session.audio.favicon_pending_url.take()
                && let Some((bus, sid, origin, in_flight)) =
                    session.prepare_favicon_capture(&fav_url)
            {
                let out = ctx.out.clone();
                let _ = thread::Builder::new()
                    .name("sage-favicon".into())
                    .spawn(move || {
                        let params = serde_json::json!({
                            "expression": super::favicons::FAVICON_CAPTURE_JS,
                            "awaitPromise": true, "returnByValue": true,
                        });
                        let res = bus.send_command_timeout(
                            Some(&sid),
                            "Runtime.evaluate",
                            params,
                            Duration::from_secs(3),
                        );
                        in_flight.store(false, std::sync::atomic::Ordering::Release);
                        if let Ok(val) = res
                            && let Some(u) = val
                                .pointer("/result/value")
                                .and_then(serde_json::Value::as_str)
                            && let Some(png) = super::favicons::decode_admitted_favicon_data_url(u)
                        {
                            out.push(|b| b.favicon = Some((origin, png)));
                        }
                    });
            }
        }
        if !is_sandbox && !frozen && last_audio_poll.elapsed() >= Duration::from_secs(1) {
            last_audio_poll = Instant::now();
            if let Ok(audible) =
                session
                    .audio
                    .poll_audible(&session.bus, &session.session_id, is_sandbox)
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
