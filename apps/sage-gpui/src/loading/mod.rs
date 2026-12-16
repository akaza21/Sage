//! Shared loading primitives for all Sage surfaces (`EE7a`, `P2-4`, `P2-5`, `loading-states-spec.md`).

mod anim;
mod placeholders;

use anim::render_list_skeleton_view;
pub use anim::{render_skeleton, render_spinner};
pub use placeholders::{
    RetryCallback, render_delayed_loading_box, render_list_skeleton, render_load_error_box,
    render_sending_pill,
};

use std::time::Duration;

use gpui::{Context, Task};

pub const SPINNER_PERIOD: Duration = Duration::from_secs(1);
pub const SKELETON_PERIOD: Duration = Duration::from_millis(2400);
pub const SHOW_DELAY: Duration = Duration::from_millis(300);
pub const SLOW_THRESHOLD: Duration = Duration::from_secs(8);

pub(super) const SPINNER_TICK_INTERVAL: Duration = Duration::from_millis(50);
pub(super) const SPINNER_STEPS_PER_REV: u32 = 20;
pub(super) const SKELETON_TICK_INTERVAL: Duration = Duration::from_millis(600);
pub(super) const SKELETON_STEPS_PER_CYCLE: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpinnerSize {
    /// 12 px inline / tab pill spinner.
    Xs,
    /// 14 px control / row spinner.
    Sm,
    /// 16 px header / card spinner.
    Md,
}

impl SpinnerSize {
    pub const fn px_value(self) -> f32 {
        match self {
            Self::Xs => 12.0,
            Self::Sm => 14.0,
            Self::Md => 16.0,
        }
    }
}

/// Phase for any delayed loading status indicator (`loading-states-spec.md` rules 2 & 3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DelayedPhase {
    /// Elapsed < 300 ms: show nothing so fast loads never flash.
    #[default]
    Hidden,
    /// Elapsed in [300 ms, 8 s): show subtle spinner or skeleton.
    Active,
    /// Elapsed >= 8 s: add a quiet slow-wait message (with Retry/Cancel where appropriate).
    Slow,
}

pub struct DelayedStatus;

impl DelayedStatus {
    pub const fn phase(elapsed: Duration) -> DelayedPhase {
        if elapsed.as_millis() < SHOW_DELAY.as_millis() {
            DelayedPhase::Hidden
        } else if elapsed.as_millis() < SLOW_THRESHOLD.as_millis() {
            DelayedPhase::Active
        } else {
            DelayedPhase::Slow
        }
    }

    pub const fn label<'a>(elapsed: Duration, active: &'a str, slow: &'a str) -> Option<&'a str> {
        match Self::phase(elapsed) {
            DelayedPhase::Hidden => None,
            DelayedPhase::Active => Some(active),
            DelayedPhase::Slow => Some(slow),
        }
    }
}

/// Drives real `Hidden -> Active (300 ms) -> Slow (8 s)` phase transitions on GPUI's executor so
/// fast loads never flash a skeleton and slow loads always surface the hint + Retry (`P2-4`).
#[derive(Default)]
pub struct DelayedLoadTracker {
    key: Option<String>,
    phase: DelayedPhase,
    task: Option<Task<()>>,
}

impl DelayedLoadTracker {
    pub fn reset(&mut self) {
        self.key = None;
        self.phase = DelayedPhase::Hidden;
        self.task = None;
    }

    /// Synchronizes tracker state against `loading` and `key` (restarting on a new key) and
    /// returns the current [`DelayedPhase`].
    pub fn sync<T: 'static>(
        &mut self,
        loading: bool,
        key: Option<&str>,
        cx: &mut Context<T>,
        slot: fn(&mut T) -> &mut Self,
    ) -> DelayedPhase {
        if !loading {
            self.reset();
            return DelayedPhase::Hidden;
        }
        let key_changed = self.key.as_deref() != key;
        if self.task.is_none() || key_changed {
            self.key = key.map(str::to_owned);
            self.phase = DelayedPhase::Hidden;
            let expected_key = self.key.clone();
            self.task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SHOW_DELAY).await;
                let keep = this
                    .update(cx, |entity, cx| {
                        let tracker = slot(entity);
                        if tracker.key != expected_key {
                            return false;
                        }
                        tracker.phase = DelayedPhase::Active;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    return;
                }
                cx.background_executor()
                    .timer(SLOW_THRESHOLD.saturating_sub(SHOW_DELAY))
                    .await;
                let _ = this.update(cx, |entity, cx| {
                    let tracker = slot(entity);
                    if tracker.key == expected_key {
                        tracker.phase = DelayedPhase::Slow;
                        cx.notify();
                    }
                });
            }));
        }
        self.phase
    }
}

/// Schedules two one-shot repaints (`SHOW_DELAY = 300 ms` and `SLOW_THRESHOLD = 8 s`) while
/// `is_still_loading` remains true. Drop the returned `Task` to cancel on load completion.
pub fn schedule_delayed_repaint<T: 'static>(
    cx: &mut Context<T>,
    is_still_loading: impl Fn(&T) -> bool + 'static,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(SHOW_DELAY).await;
        let still = this
            .update(cx, |entity, cx| {
                if is_still_loading(entity) {
                    cx.notify();
                    true
                } else {
                    false
                }
            })
            .unwrap_or(false);
        if !still {
            return;
        }
        cx.background_executor()
            .timer(SLOW_THRESHOLD.saturating_sub(SHOW_DELAY))
            .await;
        let _ = this.update(cx, |entity, cx| {
            if is_still_loading(entity) {
                cx.notify();
            }
        });
    })
}

/// Low-cost 4-step opacity curve from `1.0` down to `0.55` and back over one `2.4 s` cycle.
pub fn stepped_skeleton_opacity(phase: f32) -> f32 {
    let p = phase.rem_euclid(1.0);
    let tri = if p < 0.5 { p * 2.0 } else { (1.0 - p) * 2.0 };
    let step = (tri * 3.0).round() / 3.0;
    1.0 - step * 0.45
}
