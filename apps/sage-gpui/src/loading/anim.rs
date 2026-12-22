//! Isolated cached spinner and stepped-pulse skeleton views (`P2-5`, `EE7a`).
//!
//! Entities live in a bounded per-window global registry (no `window.use_keyed_state` owner
//! observation) and render via `AnyView::cached`, so ticks never bust cached sibling views and
//! unrelated parent re-renders never rebuild unchanged animation views. Timers stay throttled to
//! 50 ms / 600 ms, allow up to 3 missed frames before pausing, auto-stop when hidden or 0×0, and
//! restart on window activation without waiting for a parent re-render (`P2-5`).

use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    AnyElement, AnyView, App, AppContext as _, Context, ElementId, Entity, Global, Hsla,
    IntoElement, ParentElement as _, Pixels, Render, RenderOnce, StyleRefinement, Styled,
    Subscription, Task, Transformation, Window, WindowId, div, percentage, px, svg,
};
use gpui_component::v_flex;

use super::{
    SKELETON_STEPS_PER_CYCLE, SKELETON_TICK_INTERVAL, SPINNER_STEPS_PER_REV, SPINNER_TICK_INTERVAL,
    SpinnerSize, stepped_skeleton_opacity,
};
use crate::theme::SagePalette;

const MAX_ANIM_VIEWS: usize = 64;
const MAX_MISSED_TICKS: u8 = 3;
const MAX_MISSED_TICKS_UNFOCUSED: u8 = 12;
const LIST_SKELETON_WIDTHS: [f32; 6] = [180.0, 220.0, 150.0, 200.0, 165.0, 210.0];

fn render_ring_spinner_layers(size_px: f32, color: Hsla, delta: f32) -> AnyElement {
    div()
        .relative()
        .size(px(size_px))
        .flex_shrink_0()
        .child(
            svg()
                .path(crate::theme_icons::context_ring_track_svg_path())
                .size(px(size_px))
                .text_color(color.opacity(0.28))
                .absolute(),
        )
        .child(
            svg()
                .path(crate::theme_icons::context_ring_fill_svg_path(25))
                .size(px(size_px))
                .text_color(color)
                .with_transformation(Transformation::rotate(percentage(delta)))
                .absolute(),
        )
        .into_any_element()
}

#[derive(Clone, Copy, PartialEq)]
enum AnimSpec {
    Spinner {
        size: SpinnerSize,
        color: Hsla,
        keep_running_unfocused: bool,
    },
    Skeleton {
        width: Pixels,
        height: Pixels,
        radius: Pixels,
        base_color: Hsla,
    },
    ListSkeleton {
        rows: usize,
        base_color: Hsla,
        delay_show: bool,
    },
}

impl AnimSpec {
    const fn tick_interval(self) -> Duration {
        match self {
            Self::Spinner { .. } => SPINNER_TICK_INTERVAL,
            Self::Skeleton { .. } | Self::ListSkeleton { .. } => SKELETON_TICK_INTERVAL,
        }
    }

    const fn is_delayed(self) -> bool {
        matches!(
            self,
            Self::ListSkeleton {
                delay_show: true,
                ..
            }
        )
    }

    const fn keep_running_unfocused(self) -> bool {
        matches!(
            self,
            Self::Spinner {
                keep_running_unfocused: true,
                ..
            }
        )
    }

    fn render_frame(self, delta: f32, skel_opacity: f32, delay_pending: bool) -> AnyElement {
        match self {
            Self::Spinner { size, color, .. } => {
                render_ring_spinner_layers(size.px_value(), color, delta)
            }
            Self::Skeleton {
                width,
                height,
                radius,
                base_color,
            } => div()
                .w(width)
                .h(height)
                .rounded(radius)
                .flex_shrink_0()
                .bg(base_color.opacity(skel_opacity))
                .into_any_element(),
            Self::ListSkeleton {
                delay_show: true, ..
            } if delay_pending => div().into_any_element(),
            Self::ListSkeleton {
                rows, base_color, ..
            } => render_skeleton_bars(rows, base_color.opacity(skel_opacity)),
        }
    }

    fn render_anim(self, id: ElementId, visible: bool) -> AnyElement {
        if !visible {
            return self.render_frame(0.0, 1.0, false);
        }
        LoadingAnimHost {
            id,
            spec: self,
            visible,
        }
        .into_any_element()
    }
}

#[derive(Default)]
struct GlobalLoadingAnims {
    entries: HashMap<(WindowId, ElementId), Entity<LoadingAnimView>>,
}

impl Global for GlobalLoadingAnims {}

struct LoadingAnimView {
    spec: AnimSpec,
    wants_active: bool,
    visible: bool,
    missed_ticks: u8,
    delay_pending: bool,
    step: u32,
    timer: Option<Task<()>>,
    _activation_sub: Subscription,
}

impl LoadingAnimView {
    fn new(spec: AnimSpec, visible: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let activation_sub = cx.observe_window_activation(window, |view, window, cx| {
            let vp = window.viewport_size();
            let can_run = (view.spec.keep_running_unfocused() || window.is_window_active())
                && vp.width > px(0.0)
                && vp.height > px(0.0);
            if can_run && view.wants_active && view.timer.is_none() {
                view.visible = true;
                view.missed_ticks = 0;
                view.ensure_timer(cx);
                cx.notify();
            } else if !can_run && view.timer.is_some() {
                view.visible = false;
                view.timer = None;
            }
        });
        let mut view = Self {
            spec,
            wants_active: visible,
            visible: false,
            missed_ticks: 0,
            delay_pending: spec.is_delayed(),
            step: 0,
            timer: None,
            _activation_sub: activation_sub,
        };
        view.sync(spec, visible, cx);
        view
    }

    fn sync(&mut self, spec: AnimSpec, visible: bool, cx: &mut Context<Self>) {
        let interval_changed = self.spec.tick_interval() != spec.tick_interval();
        let was_stopped = self.timer.is_none();
        self.spec = spec;
        self.wants_active = visible;
        self.missed_ticks = 0;
        if !visible {
            self.visible = false;
            self.timer = None;
            self.delay_pending = spec.is_delayed();
            return;
        }
        if was_stopped {
            self.delay_pending = spec.is_delayed();
        }
        self.visible = true;
        if interval_changed {
            self.timer = None;
        }
        self.ensure_timer(cx);
    }

    fn ensure_timer(&mut self, cx: &mut Context<Self>) {
        if self.timer.is_some() {
            return;
        }
        let interval = self.spec.tick_interval();
        let initial_delay = self.delay_pending.then_some(super::SHOW_DELAY);
        self.timer = Some(cx.spawn(async move |this, cx| {
            if let Some(delay) = initial_delay {
                cx.background_executor().timer(delay).await;
                let keep = this
                    .update(cx, |v, cx| {
                        if !v.visible {
                            v.timer = None;
                            return false;
                        }
                        v.delay_pending = false;
                        v.missed_ticks = 1;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    return;
                }
            }
            loop {
                cx.background_executor().timer(interval).await;
                let keep = this
                    .update(cx, |v, cx| {
                        let max_missed = if v.spec.keep_running_unfocused() {
                            MAX_MISSED_TICKS_UNFOCUSED
                        } else {
                            MAX_MISSED_TICKS
                        };
                        if !v.visible || v.missed_ticks >= max_missed {
                            v.timer = None;
                            return false;
                        }
                        v.missed_ticks = v.missed_ticks.saturating_add(1);
                        if !cx.reduce_motion() {
                            v.step = v.step.wrapping_add(1);
                            cx.notify();
                        }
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

impl Render for LoadingAnimView {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let vp = window.viewport_size();
        let active_ok = self.spec.keep_running_unfocused() || window.is_window_active();
        if !active_ok || vp.width <= px(0.0) || vp.height <= px(0.0) {
            self.visible = false;
            self.timer = None;
        } else {
            self.missed_ticks = 0;
        }
        let delta = (self.step % SPINNER_STEPS_PER_REV) as f32 / (SPINNER_STEPS_PER_REV as f32);
        let skel_opacity = if !self.visible {
            1.0
        } else {
            stepped_skeleton_opacity(
                (self.step % SKELETON_STEPS_PER_CYCLE) as f32 / (SKELETON_STEPS_PER_CYCLE as f32),
            )
        };
        self.spec
            .render_frame(delta, skel_opacity, self.delay_pending)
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
        let key = (window.window_handle().window_id(), self.id);
        let view = match cx
            .try_global::<GlobalLoadingAnims>()
            .and_then(|reg| reg.entries.get(&key).cloned())
        {
            Some(v) => {
                v.update(cx, |state, cx| state.sync(self.spec, active, cx));
                v
            }
            None => {
                let v = cx.new(|cx| LoadingAnimView::new(self.spec, active, window, cx));
                if !cx.has_global::<GlobalLoadingAnims>() {
                    cx.set_global(GlobalLoadingAnims::default());
                }
                if cx.global::<GlobalLoadingAnims>().entries.len() >= MAX_ANIM_VIEWS {
                    let stale: Vec<_> = cx
                        .global::<GlobalLoadingAnims>()
                        .entries
                        .iter()
                        .filter(|(_, e)| e.read(cx).timer.is_none())
                        .map(|(k, _)| k.clone())
                        .collect();
                    let reg = cx.global_mut::<GlobalLoadingAnims>();
                    stale.into_iter().for_each(|k| {
                        reg.entries.remove(&k);
                    });
                    if reg.entries.len() >= MAX_ANIM_VIEWS
                        && let Some(k) = reg.entries.keys().next().cloned()
                    {
                        reg.entries.remove(&k);
                    }
                }
                cx.global_mut::<GlobalLoadingAnims>()
                    .entries
                    .insert(key, v.clone());
                v
            }
        };
        let mut style = StyleRefinement::default();
        match self.spec {
            AnimSpec::Spinner { size, .. } => {
                let d = px(size.px_value());
                (style.size.width, style.size.height, style.flex_shrink) =
                    (Some(d.into()), Some(d.into()), Some(0.0));
            }
            AnimSpec::Skeleton { width, height, .. } => {
                (style.size.width, style.size.height, style.flex_shrink) =
                    (Some(width.into()), Some(height.into()), Some(0.0));
            }
            AnimSpec::ListSkeleton { rows, .. } => {
                let h = (rows as f32) * 12.0 + (rows.saturating_sub(1) as f32) * 8.0;
                (style.size.width, style.size.height) =
                    (Some(gpui::relative(1.0).into()), Some(px(h).into()));
            }
        }
        AnyView::from(view).cached(style)
    }
}

/// Renders the shared rotating ring spinner (`loading-states-spec.md` rule 6).
/// Pauses when the window loses focus (`P2-3`); pass `visible = false` when hidden/asleep.
pub fn render_spinner(
    id: impl Into<ElementId>,
    size: SpinnerSize,
    color: Hsla,
    visible: bool,
) -> AnyElement {
    AnimSpec::Spinner {
        size,
        color,
        keep_running_unfocused: false,
    }
    .render_anim(id.into(), visible)
}

/// Rotating ring spinner that keeps ticking when unfocused — ONLY for browser tab icons (`P2-3`).
pub(crate) fn render_spinner_unfocused(
    id: impl Into<ElementId>,
    size: SpinnerSize,
    color: Hsla,
    visible: bool,
) -> AnyElement {
    AnimSpec::Spinner {
        size,
        color,
        keep_running_unfocused: true,
    }
    .render_anim(id.into(), visible)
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
    AnimSpec::Skeleton {
        width,
        height,
        radius,
        base_color: palette.text_muted.opacity(0.15),
    }
    .render_anim(id.into(), visible)
}

fn render_skeleton_bars(rows: usize, fill: Hsla) -> AnyElement {
    v_flex()
        .w_full()
        .gap(px(8.0))
        .children((0..rows.clamp(1, 6)).map(|idx| {
            div()
                .w(px(LIST_SKELETON_WIDTHS[idx % LIST_SKELETON_WIDTHS.len()]))
                .h(px(12.0))
                .rounded(px(4.0))
                .flex_shrink_0()
                .bg(fill)
        }))
        .into_any_element()
}

pub(super) fn render_list_skeleton_view(
    id: ElementId,
    rows: usize,
    palette: &SagePalette,
    visible: bool,
    delay_show: bool,
) -> AnyElement {
    AnimSpec::ListSkeleton {
        rows: rows.clamp(1, 6),
        base_color: palette.text_muted.opacity(0.15),
        delay_show,
    }
    .render_anim(id, visible)
}
