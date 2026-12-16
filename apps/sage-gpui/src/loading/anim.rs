//! Isolated cached spinner and stepped-pulse skeleton views (`P2-5`, `EE7a`).
//!
//! Entities live in a bounded per-window global registry (no `window.use_keyed_state` owner
//! observation) and render via `AnyView::cached`, so ticks never bust cached sibling views and
//! unrelated parent re-renders never rebuild unchanged animation views. (GPUI's `mark_view_dirty`
//! still walks the ancestor path when the animation view itself ticks, so timers stay throttled to
//! 50 ms / 600 ms and auto-stop after one missed frame when hidden, minimized, unmounted, or 0×0.)

use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    AnyElement, AnyView, App, AppContext as _, Context, ElementId, Entity, Global, Hsla,
    IntoElement, ParentElement as _, Pixels, Render, RenderOnce, StyleRefinement, Styled, Task,
    Transformation, Window, WindowId, div, percentage, px, svg,
};
use gpui_component::{IconName, IconNamed as _, v_flex};

use super::{
    SKELETON_STEPS_PER_CYCLE, SKELETON_TICK_INTERVAL, SPINNER_STEPS_PER_REV, SPINNER_TICK_INTERVAL,
    SpinnerSize, stepped_skeleton_opacity,
};
use crate::theme::SagePalette;

const MAX_ANIM_VIEWS: usize = 64;
const LIST_SKELETON_WIDTHS: [f32; 6] = [180.0, 220.0, 150.0, 200.0, 165.0, 210.0];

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
}

#[derive(Default)]
struct GlobalLoadingAnims {
    entries: HashMap<(WindowId, ElementId), Entity<LoadingAnimView>>,
}

impl Global for GlobalLoadingAnims {}

struct LoadingAnimView {
    spec: AnimSpec,
    visible: bool,
    rendered_since_tick: bool,
    delay_pending: bool,
    step: u32,
    timer: Option<Task<()>>,
}

impl LoadingAnimView {
    fn new(spec: AnimSpec, visible: bool, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            spec,
            visible: false,
            rendered_since_tick: true,
            delay_pending: matches!(
                spec,
                AnimSpec::ListSkeleton {
                    delay_show: true,
                    ..
                }
            ),
            step: 0,
            timer: None,
        };
        view.sync(spec, visible, cx);
        view
    }

    fn sync(&mut self, spec: AnimSpec, visible: bool, cx: &mut Context<Self>) {
        let interval_changed = self.spec.tick_interval() != spec.tick_interval();
        let was_stopped = self.timer.is_none();
        self.spec = spec;
        self.rendered_since_tick = true;
        if !visible {
            self.visible = false;
            self.timer = None;
            self.delay_pending = matches!(
                spec,
                AnimSpec::ListSkeleton {
                    delay_show: true,
                    ..
                }
            );
            return;
        }
        if was_stopped {
            self.delay_pending = matches!(
                spec,
                AnimSpec::ListSkeleton {
                    delay_show: true,
                    ..
                }
            );
        }
        self.visible = true;
        if interval_changed {
            self.timer = None;
        }
        if self.timer.is_none() {
            let interval = self.spec.tick_interval();
            let initial_delay = if self.delay_pending {
                Some(super::SHOW_DELAY)
            } else {
                None
            };
            self.timer = Some(cx.spawn(async move |this, cx| {
                if let Some(delay) = initial_delay {
                    cx.background_executor().timer(delay).await;
                    let keep = this
                        .update(cx, |view, cx| {
                            if !view.visible || !view.rendered_since_tick {
                                view.timer = None;
                                return false;
                            }
                            view.delay_pending = false;
                            view.rendered_since_tick = false;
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
                        .update(cx, |view, cx| {
                            if !view.visible || !view.rendered_since_tick {
                                view.timer = None;
                                return false;
                            }
                            view.rendered_since_tick = false;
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
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let vp = window.viewport_size();
        if vp.width <= px(0.0) || vp.height <= px(0.0) {
            self.visible = false;
            self.timer = None;
        } else {
            self.rendered_since_tick = true;
        }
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
            AnimSpec::ListSkeleton {
                rows,
                base_color,
                delay_show,
            } => {
                if delay_show && self.delay_pending {
                    return div().into_any_element();
                }
                let phase = (self.step % SKELETON_STEPS_PER_CYCLE) as f32
                    / (SKELETON_STEPS_PER_CYCLE as f32);
                let opacity = if self.visible {
                    stepped_skeleton_opacity(phase)
                } else {
                    1.0
                };
                render_skeleton_bars(rows, base_color.opacity(opacity))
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
        let key = (window.window_handle().window_id(), self.id);
        let existing = cx
            .try_global::<GlobalLoadingAnims>()
            .and_then(|reg| reg.entries.get(&key).cloned());
        let view = match existing {
            Some(v) => {
                v.update(cx, |state, cx| state.sync(self.spec, active, cx));
                v
            }
            None => {
                let v = cx.new(|cx| LoadingAnimView::new(self.spec, active, cx));
                if !cx.has_global::<GlobalLoadingAnims>() {
                    cx.set_global(GlobalLoadingAnims::default());
                }
                let stale_keys: Vec<(WindowId, ElementId)> = cx
                    .global::<GlobalLoadingAnims>()
                    .entries
                    .iter()
                    .filter(|(_, e)| e.read(cx).timer.is_none())
                    .map(|(k, _)| k.clone())
                    .collect();
                let reg = cx.global_mut::<GlobalLoadingAnims>();
                if reg.entries.len() >= MAX_ANIM_VIEWS {
                    for k in stale_keys {
                        reg.entries.remove(&k);
                    }
                    if reg.entries.len() >= MAX_ANIM_VIEWS
                        && let Some(any_key) = reg.entries.keys().next().cloned()
                    {
                        reg.entries.remove(&any_key);
                    }
                }
                reg.entries.insert(key, v.clone());
                v
            }
        };
        AnyView::from(view).cached(StyleRefinement::default())
    }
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

fn render_skeleton_bars(rows: usize, fill: Hsla) -> AnyElement {
    let mut col = v_flex().w_full().gap(px(8.0));
    for idx in 0..rows.clamp(1, 6) {
        col = col.child(
            div()
                .w(px(LIST_SKELETON_WIDTHS[idx % LIST_SKELETON_WIDTHS.len()]))
                .h(px(12.0))
                .rounded(px(4.0))
                .flex_shrink_0()
                .bg(fill),
        );
    }
    col.into_any_element()
}

pub(super) fn render_list_skeleton_view(
    id: ElementId,
    rows: usize,
    palette: &SagePalette,
    visible: bool,
    delay_show: bool,
) -> AnyElement {
    let base_color = palette.text_muted.opacity(0.15);
    let count = rows.clamp(1, 6);
    if !visible {
        return render_skeleton_bars(count, base_color);
    }
    LoadingAnimHost {
        id,
        spec: AnimSpec::ListSkeleton {
            rows: count,
            base_color,
            delay_show,
        },
        visible,
    }
    .into_any_element()
}
