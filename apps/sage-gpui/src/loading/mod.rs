//! Shared loading primitives for all Sage surfaces (`EE7a`, `loading-states-spec.md`).
//!
//! - [`render_spinner`]: rotating `LoaderCircle` (1 rev/s), `text_muted` by default, repaints only
//!   while visible.
//! - [`render_skeleton`]: `text_muted` (~15% alpha) block/pill with a low-cost 4-step pulse over
//!   2.4 s (`1.0` -> `0.55`), repaints only while visible.
//! - [`DelayedStatus`]: suppresses fast loads under 300 ms (`Hidden`), shows active status between
//!   300 ms and 8 s (`Active`), and surfaces a slow-wait hint after 8 s (`Slow`).

use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, Context, ElementId, Hsla, IntoElement as _,
    ParentElement as _, Pixels, SharedString, Styled, Task, Transformation, div, percentage, px,
    svg,
};
use gpui_component::{IconName, IconNamed as _, v_flex};

use crate::theme::SagePalette;

pub const SPINNER_PERIOD: Duration = Duration::from_secs(1);
pub const SKELETON_PERIOD: Duration = Duration::from_millis(2400);
pub const SHOW_DELAY: Duration = Duration::from_millis(300);
pub const SLOW_THRESHOLD: Duration = Duration::from_secs(8);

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

/// Renders the shared rotating `LoaderCircle` spinner (`loading-states-spec.md` rule 6).
///
/// Pass `visible = false` when the owning tab or surface is hidden/asleep so zero animation
/// frames are scheduled.
pub fn render_spinner(
    id: impl Into<ElementId>,
    size: SpinnerSize,
    color: Hsla,
    visible: bool,
) -> AnyElement {
    let sz = px(size.px_value());
    let base = svg()
        .path(IconName::LoaderCircle.path())
        .size(sz)
        .flex_shrink_0()
        .text_color(color);
    if !visible {
        return base.into_any_element();
    }
    base.with_animation(id, Animation::new(SPINNER_PERIOD).repeat(), |el, delta| {
        el.with_transformation(Transformation::rotate(percentage(delta)))
    })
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
    let block = div().w(width).h(height).rounded(radius).flex_shrink_0();
    if !visible {
        return block.bg(base_color).into_any_element();
    }
    block
        .with_animation(
            id,
            Animation::new(SKELETON_PERIOD).repeat(),
            move |el, delta| el.bg(base_color.opacity(stepped_skeleton_opacity(delta))),
        )
        .into_any_element()
}

/// Renders a vertical stack of stepped-pulse list skeleton rows (`loading-states-spec.md` rule 2).
pub fn render_list_skeleton(
    id_prefix: impl Into<SharedString>,
    rows: usize,
    palette: SagePalette,
    visible: bool,
) -> AnyElement {
    const WIDTHS: [f32; 6] = [180.0, 220.0, 150.0, 200.0, 165.0, 210.0];
    let prefix = id_prefix.into();
    let count = rows.clamp(1, 6);
    let mut col = v_flex().w_full().gap(px(8.0));
    for idx in 0..count {
        col = col.child(render_skeleton(
            SharedString::from(format!("{prefix}-{idx}")),
            px(WIDTHS[idx % WIDTHS.len()]),
            px(12.0),
            px(4.0),
            &palette,
            visible,
        ));
    }
    col.into_any_element()
}
