//! Shared interactive zoom/pan GPUI viewport stage (`Ctrl+Wheel`, drag-to-pan, double-click Fit)
//! reused identically by `DiagramCanvas`, `Lightbox`, and `ImageViewer`.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, Entity, ImageSource, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels,
    ScrollEvent, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};

use super::hit_index::{DiagramHitIndex, should_show_hover_callout};
use super::normalize::ViewportRasterPlan;
use super::raster::CachedDiagram;
use super::stage_interactions::{
    StageInteractionState, hit_intrinsic_center_at, wrap_stage_interactions,
};
use super::text_overlay::{ViewportImageCrop, render_image_with_optional_overlay};
use super::zoom_pan::{
    MAX_ZOOM, MIN_ZOOM, ZoomControlsSpec, ZoomPanState, artifact_stage_height,
    render_zoom_controls, scroll_event_zoom_lines,
};
use crate::theme::SagePalette;

pub(super) const STAGE_FIT_PAD_PX: f32 = 12.0;

/// Window-scoped zoom/pan state plus measured viewport bounds and hover/click interaction state.
#[derive(Default)]
pub struct ZoomStageState {
    pub viewport: ZoomPanState,
    pub bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub discrete_zoom_gen: u64,
    pub(super) last_viewport_discrete_gen: Cell<u64>,
    pub interaction: StageInteractionState,
}

impl ZoomStageState {
    pub fn natural_100() -> Self {
        Self {
            viewport: ZoomPanState::natural_100(),
            ..Self::default()
        }
    }

    pub fn bump_discrete_zoom(&mut self) {
        self.discrete_zoom_gen = self.discrete_zoom_gen.wrapping_add(1);
    }
}

/// Configuration for rendering a clipped interactive zoom/pan stage.
pub struct ZoomStageOptions {
    pub id: String,
    pub fixed_height_px: Option<f32>,
    pub max_stage_height_px: Option<f32>,
    pub base_size: (f32, f32),
    pub default_viewport: (f32, f32),
    pub show_floating_controls: bool,
    pub fit_padding_px: f32,
    pub effective_scale: Option<f32>,
    pub hit_index: Option<Arc<DiagramHitIndex>>,
}

fn zoom_btn_action(
    st: &Entity<ZoomStageState>,
    f: impl Fn(&mut ZoomPanState) + 'static,
) -> impl Fn(&mut App) + 'static {
    let st = st.clone();
    move |cx| {
        st.update(cx, |s, cx| {
            f(&mut s.viewport);
            s.interaction.clear_hover();
            s.bump_discrete_zoom();
            cx.notify();
        });
    }
}

/// Renders a compact zoom control bar (`-` / `100%` / `+` / `Fit`) wired directly to `ZoomStageState`.
pub fn render_stage_zoom_controls(
    id: &str,
    stage_state: &Entity<ZoomStageState>,
    effective_scale: Option<f32>,
    p: SagePalette,
    cx: &App,
) -> AnyElement {
    let vp = stage_state.read(cx).viewport;
    render_zoom_controls(
        ZoomControlsSpec {
            id,
            vp,
            effective_scale,
            palette: p,
        },
        zoom_btn_action(stage_state, move |v| v.zoom_out_from(effective_scale)),
        zoom_btn_action(stage_state, |v| v.reset_to_100()),
        zoom_btn_action(stage_state, move |v| v.zoom_in_from(effective_scale)),
        zoom_btn_action(stage_state, |v| v.reset_fit()),
    )
}

fn stage_dims(bounds: Option<Bounds<Pixels>>, fallback: (f32, f32)) -> (f32, f32) {
    bounds
        .map(|b| {
            (
                f32::from(b.size.width).max(1.0),
                f32::from(b.size.height).max(1.0),
            )
        })
        .unwrap_or(fallback)
}

/// Renders an interactive zoom/pan viewport stage with `Ctrl+Wheel` zoom, clamped drag-to-pan,
/// double-click Fit reset, hover-node callout + click-to-focus, and optional floating controls.
pub fn render_zoom_stage(
    opts: ZoomStageOptions,
    stage_state: &Entity<ZoomStageState>,
    content: AnyElement,
    backdrop: Option<AnyElement>,
    p: SagePalette,
    cx: &App,
) -> AnyElement {
    let (vp, bounds_cell, stage_content, callout_card, can_focus_hover, eff_scale) = {
        let st = stage_state.read(cx);
        let eff = opts.effective_scale.unwrap_or(st.viewport.zoom);
        let sz = stage_dims(st.bounds.get(), opts.default_viewport);
        let (sc, cc, cf) = wrap_stage_interactions(
            content,
            opts.hit_index.clone(),
            &st.interaction,
            st.viewport,
            eff,
            sz,
            p,
        );
        (st.viewport, st.bounds.clone(), sc, cc, cf, eff)
    };
    let ((base_w, base_h), (def_vw, def_vh)) = (opts.base_size, opts.default_viewport);
    let [s_sc, s_dn, s_mv, s_up, s_out, s_hv] = std::array::from_fn(|_| stage_state.clone());
    let [b_sc, b_mv, b_up] = std::array::from_fn(|_| bounds_cell.clone());
    let (hi_mv, hi_up) = (opts.hit_index.clone(), opts.hit_index.clone());
    let stage_grp = SharedString::from(format!("{}-stage-grp", opts.id));
    let overlay = opts.show_floating_controls.then(|| {
        let grp = stage_grp.clone();
        div()
            .absolute()
            .bottom(px(8.0))
            .right(px(8.0))
            .shadow_sm()
            .when(vp.fit_mode, |d| {
                d.opacity(0.68).group_hover(grp, |s| s.opacity(1.0))
            })
            .child(render_stage_zoom_controls(
                &opts.id,
                stage_state,
                opts.effective_scale,
                p,
                cx,
            ))
    });

    let stage_dbg = format!("{}-stage", opts.id);
    let is_grabbing = vp.dragging && vp.has_drag_moved();
    div()
        .id(SharedString::from(stage_dbg.clone()))
        .group(stage_grp)
        .debug_selector(move || stage_dbg.clone())
        .relative()
        .w_full()
        .bg(p.window)
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center()
        .when_some(opts.fixed_height_px, |d, h| d.h(px(h)))
        .when(opts.fixed_height_px.is_none(), |d| {
            d.flex_1().h_full().min_h_0()
        })
        .when(is_grabbing, |d| d.cursor_grabbing())
        .when(!is_grabbing && can_focus_hover, |d| d.cursor_pointer())
        .when(!is_grabbing && !can_focus_hover, |d| d.cursor_grab())
        .on_hover(move |&entered, _, cx| {
            if !entered {
                s_hv.update(cx, |s, cx| {
                    if s.interaction.clear_hover() {
                        cx.notify();
                    }
                });
            }
        })
        .on_scroll(move |ev: &ScrollEvent, _, cx| {
            let bounds = b_sc.get();
            let (vw, vh) = stage_dims(bounds, (def_vw, def_vh));
            if ev.modifiers.control || ev.modifiers.platform {
                let d = scroll_event_zoom_lines(ev);
                let cur = bounds.map(|b| {
                    let (cx0, cy0) = (
                        f32::from(b.origin.x) + f32::from(b.size.width) * 0.5,
                        f32::from(b.origin.y) + f32::from(b.size.height) * 0.5,
                    );
                    (
                        f32::from(ev.position.x) - cx0,
                        f32::from(ev.position.y) - cy0,
                    )
                });
                s_sc.update(cx, |s, cx| {
                    s.interaction.clear_hover();
                    let nh = if let Some(mh) = opts.max_stage_height_px {
                        s.viewport.apply_wheel_zoom_with_stage_height(
                            d,
                            opts.effective_scale,
                            cur,
                            vh,
                            |z| artifact_stage_height(base_h * z, mh),
                        )
                    } else {
                        s.viewport
                            .apply_wheel_zoom_from(d, opts.effective_scale, cur);
                        vh
                    };
                    s.viewport.clamp_pan(base_w, base_h, vw, nh);
                    cx.notify();
                });
                cx.stop_propagation();
                return;
            }
            let (rdx, rdy) = match ev.delta {
                gpui::ScrollDelta::Lines(pt) => (pt.x * 48.0, pt.y * 48.0),
                gpui::ScrollDelta::Pixels(pt) => (f32::from(pt.x), f32::from(pt.y)),
            };
            let panned = s_sc.update(cx, |s, cx| {
                let (ox, oy) = (
                    base_w * s.viewport.zoom > vw + 1.0,
                    base_h * s.viewport.zoom > vh + 1.0,
                );
                if s.viewport.fit_mode || (!ox && !oy) {
                    return false;
                }
                let (dx, dy) = if ev.modifiers.shift || (ox && !oy && rdx.abs() < 0.5) {
                    (rdy + rdx, 0.0)
                } else {
                    (rdx, rdy)
                };
                let moved = s.viewport.pan_by(dx, dy, base_w, base_h, vw, vh);
                if moved {
                    s.interaction.clear_hover();
                    cx.notify();
                }
                moved
            });
            if panned {
                cx.stop_propagation();
            }
        })
        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
            let (mx, my) = (f32::from(ev.position.x), f32::from(ev.position.y));
            s_dn.update(cx, |s, cx| {
                if ev.click_count >= 2 {
                    s.viewport.reset_fit();
                    s.interaction.clear_hover();
                    s.interaction.end_press();
                    s.bump_discrete_zoom();
                } else {
                    s.viewport.begin_drag(mx, my);
                    s.interaction.begin_press(mx, my);
                }
                cx.notify();
            });
            cx.stop_propagation();
        })
        .on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
            let (mx, my) = (f32::from(ev.position.x), f32::from(ev.position.y));
            if ev.pressed_button == Some(MouseButton::Left) {
                let (vw, vh) = stage_dims(b_mv.get(), (def_vw, def_vh));
                s_mv.update(cx, |s, cx| {
                    if s.viewport.dragging && s.interaction.record_move_during_press(mx, my) {
                        s.interaction.clear_hover();
                        if s.viewport.fit_mode {
                            s.viewport.zoom = eff_scale.clamp(MIN_ZOOM, MAX_ZOOM);
                        }
                        s.viewport.update_drag(mx, my, base_w, base_h, vw, vh);
                        cx.notify();
                    }
                });
            } else if hi_mv.is_some() {
                s_mv.update(cx, |s, cx| {
                    if !s.viewport.dragging
                        && s.interaction.update_hover(
                            hi_mv.as_deref(),
                            eff_scale,
                            (mx, my),
                            b_mv.get(),
                        )
                    {
                        cx.notify();
                    }
                });
            }
        })
        .on_mouse_up(MouseButton::Left, move |ev: &MouseUpEvent, _, cx| {
            let (mx, my) = (f32::from(ev.position.x), f32::from(ev.position.y));
            s_up.update(cx, |s, cx| {
                let was_drag = s.viewport.dragging;
                let moved = s.interaction.end_press() || s.viewport.has_drag_moved();
                s.viewport.end_drag();
                if was_drag
                    && !moved
                    && ev.click_count == 1
                    && s.viewport.fit_mode
                    && should_show_hover_callout(eff_scale)
                    && let Some(hi) = hi_up.as_deref()
                    && let Some((cx_i, cy_i)) = hit_intrinsic_center_at(
                        hi,
                        s.interaction.image_bounds.get(),
                        (mx, my),
                        (base_w, base_h),
                    )
                {
                    let (vw, vh) = stage_dims(b_up.get(), (def_vw, def_vh));
                    let next_h = opts
                        .max_stage_height_px
                        .map_or(vh, |mh| artifact_stage_height(base_h, mh));
                    s.viewport
                        .focus_point_at_100(cx_i, cy_i, base_w, base_h, vw, next_h);
                    s.interaction.clear_hover();
                    s.bump_discrete_zoom();
                    cx.notify();
                } else if was_drag {
                    cx.notify();
                }
            });
        })
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
            s_out.update(cx, |s, cx| {
                s.interaction.end_press();
                if s.viewport.dragging {
                    s.viewport.end_drag();
                    cx.notify();
                }
            });
        })
        .when_some(backdrop, |d, bg| d.child(bg))
        .child(crate::popover::bounds_tracker(bounds_cell))
        .child(
            div()
                .relative()
                .when(vp.fit_mode, |d| {
                    d.size_full()
                        .when(opts.fit_padding_px > 0.0, |d| d.p(px(opts.fit_padding_px)))
                        .flex()
                        .items_center()
                        .justify_center()
                })
                .when(!vp.fit_mode, |d| {
                    d.flex_shrink_0().left(px(vp.pan_x)).top(px(vp.pan_y))
                })
                .child(stage_content),
        )
        .when_some(callout_card, |d, card| d.child(card))
        .when_some(overlay, |d, ov| d.child(ov))
        .into_any_element()
}

/// Layout parameters for rendering a framed Artifact Pane diagram zoom stage.
pub(super) struct ArtifactZoomStageSpec {
    pub vspec: super::normalize::ViewportRasterSpec,
    pub plan: ViewportRasterPlan,
    pub max_stage_h: f32,
}

/// Renders a framed interactive zoom/pan stage for an Artifact-pane diagram entry, sizing the
/// painted image box to `(plan.display_w, plan.display_h)` for exact 1:1 device-pixel lock.
pub(super) fn render_diagram_zoom_stage(
    id: &str,
    entry: CachedDiagram,
    stage: ArtifactZoomStageSpec,
    stage_state: &Entity<ZoomStageState>,
    p: SagePalette,
    cx: &App,
) -> AnyElement {
    let ArtifactZoomStageSpec {
        vspec,
        plan,
        max_stage_h,
    } = stage;
    let sz = entry.render_image.size(0);
    let crop = entry.crop.map(|rect| ViewportImageCrop {
        rect,
        effective_scale: plan.shown_scale,
        scale_factor: vspec.scale_factor,
        img_px: (sz.width.0, sz.height.0),
    });
    let pic = render_image_with_optional_overlay(
        format!("{id}-stage-img"),
        ImageSource::Render(entry.render_image),
        (plan.display_w, plan.display_h),
        crop,
        entry.text_overlay.map(|ov| (ov, plan.bold_small_text)),
    );
    render_zoom_stage(
        ZoomStageOptions {
            id: id.to_owned(),
            fixed_height_px: Some(vspec.stage_h),
            max_stage_height_px: Some(max_stage_h),
            base_size: (entry.width.max(1.0), entry.height.max(1.0)),
            default_viewport: (vspec.stage_w, vspec.stage_h),
            show_floating_controls: true,
            fit_padding_px: STAGE_FIT_PAD_PX,
            effective_scale: Some(plan.shown_scale),
            hit_index: entry.hit_index,
        },
        stage_state,
        pic,
        None,
        p,
        cx,
    )
}
