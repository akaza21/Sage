//! Shared loading primitives for all Sage surfaces (`EE7a`, `P2-7`, `loading-states-spec.md`).
//!
//! - [`render_spinner`]: rotating `LoaderCircle` (1 rev/s, throttled to 20 fps via a keyed timer
//!   view instead of vsync `with_animation`) that stops immediately when `visible == false`,
//!   unmounted, or in a 0×0 viewport.
//! - [`render_skeleton`]: `text_muted` (~15% alpha) block/pill with a 4-step pulse over 2.4 s
//!   (`1.0` -> `0.55`, ticking only every 600 ms / ~1.7 Hz instead of display refresh rate).
//! - [`DelayedStatus`]: suppresses fast loads under 300 ms (`Hidden`), shows active status between
//!   300 ms and 8 s (`Active`), and surfaces a slow-wait hint after 8 s (`Slow`).

mod placeholders;
pub use placeholders::{
    RetryCallback, render_delayed_loading_box, render_list_skeleton, render_load_error_box,
    render_sending_pill,
};

use std::time::Duration;

use gpui::{
    AnyElement, App, Context, ElementId, Hsla, IntoElement, Pixels, Render, RenderOnce, Styled,
    Task, Transformation, Window, div, percentage, px, svg,
};
use gpui_component::{IconName, IconNamed as _};

use crate::theme::SagePalette;

pub const SPINNER_PERIOD: Duration = Duration::from_secs(1);
pub const SKELETON_PERIOD: Duration = Duration::from_millis(2400);
pub const SHOW_DELAY: Duration = Duration::from_millis(300);
pub const SLOW_THRESHOLD: Duration = Duration::from_secs(8);

const SPINNER_TICK_INTERVAL: Duration = Duration::from_millis(50);
const SPINNER_STEPS_PER_REV: u32 = 20;
const SKELETON_TICK_INTERVAL: Duration = Duration::from_millis(600);
const SKELETON_STEPS_PER_CYCLE: u32 = 4;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelayedPhase {
    /// Elapsed < 300 ms: show nothing so fast loads never flash.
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

/// Schedules two one-shot repaints (`SHOW_DELAY = 300 ms` and `SLOW_THRESHOLD = 8 s`) while
/// `is_still_loading` remains true so `DelayedStatus` transitions always repaint without ad-hoc
/// per-caller timers (`EE7a`, `P3-4`). Drop the returned `Task` to cancel on load completion.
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
        let rem = SLOW_THRESHOLD.saturating_sub(SHOW_DELAY);
        cx.background_executor().timer(rem).await;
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

#[derive(Clone, Copy, PartialEq)]
enum AnimSpec {
    Spinner {
        size: SpinnerSize,
        color: Hsla,
    },
    Skeleton {
        width: Pixels,
        height: Pixels,
        radius: Pixels,
        base_color: Hsla,
    },
}

impl AnimSpec {
    const fn tick_interval(self) -> Duration {
        match self {
            Self::Spinner { .. } => SPINNER_TICK_INTERVAL,
            Self::Skeleton { .. } => SKELETON_TICK_INTERVAL,
        }
    }
}

struct LoadingAnimView {
    spec: AnimSpec,
    visible: bool,
    step: u32,
    timer: Option<Task<()>>,
}

impl LoadingAnimView {
    fn new(spec: AnimSpec, visible: bool, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            spec,
            visible: false,
            step: 0,
            timer: None,
        };
        view.sync(spec, visible, cx);
        view
    }

    fn sync(&mut self, spec: AnimSpec, visible: bool, cx: &mut Context<Self>) {
        let interval_changed = self.spec.tick_interval() != spec.tick_interval();
        self.spec = spec;
        if !visible {
            self.visible = false;
            self.timer = None;
            return;
        }
        self.visible = true;
        if interval_changed {
            self.timer = None;
        }
        if self.timer.is_none() {
            let interval = self.spec.tick_interval();
            self.timer = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(interval).await;
                    let keep = this
                        .update(cx, |view, cx| {
                            if !view.visible {
                                view.timer = None;
                                return false;
                            }
                            view.step = view.step.wrapping_add(1);
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !keep {
                        break;
                    }
                }
            }));
        }
    }
}

impl Render for LoadingAnimView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        match self.spec {
            AnimSpec::Spinner { size, color } => {
                let delta =
                    (self.step % SPINNER_STEPS_PER_REV) as f32 / (SPINNER_STEPS_PER_REV as f32);
                svg()
                    .path(IconName::LoaderCircle.path())
                    .size(px(size.px_value()))
                    .flex_shrink_0()
                    .text_color(color)
                    .with_transformation(Transformation::rotate(percentage(delta)))
                    .into_any_element()
            }
            AnimSpec::Skeleton {
                width,
                height,
                radius,
                base_color,
            } => {
                let phase = (self.step % SKELETON_STEPS_PER_CYCLE) as f32
                    / (SKELETON_STEPS_PER_CYCLE as f32);
                let opacity = if self.visible {
                    stepped_skeleton_opacity(phase)
                } else {
                    1.0
                };
                div()
                    .w(width)
                    .h(height)
                    .rounded(radius)
                    .flex_shrink_0()
                    .bg(base_color.opacity(opacity))
                    .into_any_element()
            }
        }
    }
}

#[derive(IntoElement)]
struct LoadingAnimHost {
    id: ElementId,
    spec: AnimSpec,
    visible: bool,
}

impl RenderOnce for LoadingAnimHost {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let vp = window.viewport_size();
        let active = self.visible && vp.width > px(0.0) && vp.height > px(0.0);
        let view = window.use_keyed_state(self.id, cx, |_, cx| {
            LoadingAnimView::new(self.spec, active, cx)
        });
        view.update(cx, |v, cx| v.sync(self.spec, active, cx));
        view
    }
}

/// Renders the shared rotating `LoaderCircle` spinner (`loading-states-spec.md` rule 6).
///
/// Pass `visible = false` when the owning tab or surface is hidden/asleep so zero animation
/// frames are scheduled. Ticks repaint only the isolated spinner view, never the parent view.
pub fn render_spinner(
    id: impl Into<ElementId>,
    size: SpinnerSize,
    color: Hsla,
    visible: bool,
) -> AnyElement {
    if !visible {
        return svg()
            .path(IconName::LoaderCircle.path())
            .size(px(size.px_value()))
            .flex_shrink_0()
            .text_color(color)
            .into_any_element();
    }
    LoadingAnimHost {
        id: id.into(),
        spec: AnimSpec::Spinner { size, color },
        visible,
    }
    .into_any_element()
}

/// Renders a shared stepped-pulse skeleton block/pill (`loading-states-spec.md` rule 7).
pub fn render_skeleton(
    id: impl Into<ElementId>,
    width: Pixels,
    height: Pixels,
    radius: Pixels,
    palette: &SagePalette,
    visible: bool,
) -> AnyElement {
    let base_color = palette.text_muted.opacity(0.15);
    if !visible {
        return div()
            .w(width)
            .h(height)
            .rounded(radius)
            .flex_shrink_0()
            .bg(base_color)
            .into_any_element();
    }
    LoadingAnimHost {
        id: id.into(),
        spec: AnimSpec::Skeleton {
            width,
            height,
            radius,
            base_color,
        },
        visible,
    }
    .into_any_element()
}
