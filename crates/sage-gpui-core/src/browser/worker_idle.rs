//! Frozen-first worker wait loop and screencast-delivery telemetry (`#1439`).
//!
//! Extracted from `browser/worker.rs` so `worker.rs` stays well below the 400 non-comment
//! line cap and frozen tabs park strictly on the `Condvar` with zero timed wakeups or
//! stale `input_frame_due` deliveries.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use sage_core::sync::lock;

use super::chromium::ChromiumSession;
use super::worker::Slot;
use super::worker_dispatch::WorkerCtx;

static SCREENCAST_DELIVERED_TOTAL: AtomicU64 = AtomicU64::new(0);
static SCREENCAST_DELIVERED_WHILE_FROZEN: AtomicU64 = AtomicU64::new(0);

pub(super) fn record_screencast_delivery(frozen: bool) {
    SCREENCAST_DELIVERED_TOTAL.fetch_add(1, Ordering::Relaxed);
    if frozen {
        SCREENCAST_DELIVERED_WHILE_FROZEN.fetch_add(1, Ordering::Relaxed);
    }
}

/// Process-wide count of screencast frames delivered while a browser worker was frozen (`#1439`).
pub fn screencast_deliveries_while_frozen() -> u64 {
    SCREENCAST_DELIVERED_WHILE_FROZEN.load(Ordering::Acquire)
}

pub fn screencast_deliveries_total() -> u64 {
    SCREENCAST_DELIVERED_TOTAL.load(Ordering::Acquire)
}

/// Parks the browser worker until a command arrives, shutdown is requested, or the next
/// active (non-frozen) timer expires (`#1439`).
///
/// When `ctx.frozen` is true, checks freeze BEFORE `input_frame_due` and `answer_poll`,
/// parking indefinitely on `Condvar::wait` with zero idle wakeups.
pub(super) fn wait_for_next_work<'a>(
    shared: &'a (Mutex<Slot>, Condvar),
    ctx: &WorkerCtx,
    session: &ChromiumSession,
    last_audio_poll: Instant,
) -> MutexGuard<'a, Slot> {
    let mut s = lock(&shared.0);
    if ctx.frozen || ctx.frame_gate.is_frozen() {
        while s.is_idle() {
            s = shared.1.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        return s;
    }
    if let Some(due) = session.input_frame_due {
        let wait = due.saturating_duration_since(Instant::now());
        return shared
            .1
            .wait_timeout_while(s, wait, |slot| slot.is_idle())
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    if !ctx.screencast_enabled {
        while s.is_idle() {
            if let Some(wait) = ctx.answer_poll(session) {
                s = shared
                    .1
                    .wait_timeout(s, wait)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
                break;
            } else if ctx.is_sandbox {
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
    s
}
