//! Shared interactive zoom/pan GPUI viewport stage (`Ctrl+Wheel`, drag-to-pan, double-click Fit)
//! reused identically by `DiagramCanvas`, `Lightbox`, and `ImageViewer`.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Entity, ImageSource, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, ParentElement as _, Pixels,
    ScrollEvent, SharedString, Styled as _, StyledImage as _, div, img,
    prelude::FluentBuilder as _, px,
};

use super::normalize::ViewportRasterPlan;
use super::raster::CachedDiagram;
use super::zoom_pan::{
    ZoomControlsSpec, ZoomPanState, artifact_stage_height, render_zoom_controls,
    scroll_event_zoom_lines,
};
use crate::theme::SagePalette;

pub(super) const STAGE_FIT_PAD_PX: f32 = 12.0;
type StageClampCtx = (f32, f32, f32, f32, Option<f32>);

fn stage_viewport_size(bounds: Option<Bounds<Pixels>>, fallback: (f32, f32)) -> (f32, f32) {
    bounds.map_or(fallback, |b| {
        (f32::from(b.size.width), f32::from(b.size.height))
    })
}

fn end_stage_drag(st: &Entity<ZoomStageState>, cx: &mut App) {
    st.update(cx, |s, cx| {
        if s.viewport.dragging {
            s.viewport.end_drag();
            cx.notify();
        }
    });
}

/// Window-scoped zoom/pan state plus measured viewport bounds for one interactive stage.
pub struct ZoomStageState {
    pub viewport: ZoomPanState,
    pub bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub discrete_zoom_gen: u64,
    pub(super) last_viewport_discrete_gen: Cell<u64>,
    last_clamp_ctx: Cell<Option<StageClampCtx>>,
}

impl Default for ZoomStageState {
    fn default() -> Self {
        Self {
            viewport: ZoomPanState::fit(),
            bounds: Rc::new(Cell::new(None)),
            discrete_zoom_gen: 0,
            last_viewport_discrete_gen: Cell::new(0),
            last_clamp_ctx: Cell::new(None),
        }
    }
}

impl ZoomStageState {
    pub fn natural_100() -> Self {
        Self {
            viewport: ZoomPanState::natural_100(),
            ..Self::default()
        }
    }

    fn bump_discrete_zoom(&mut self) {
        self.discrete_zoom_gen = self.discrete_zoom_gen.wrapping_add(1);
    }

    fn reclamp_after_discrete_zoom(&mut self) {
        if let Some((bw, bh, dvw, dvh, max_h)) = self.last_clamp_ctx.get() {
            let (vw, vh) = stage_viewport_size(self.bounds.get(), (dvw, dvh));
            let next_vh = max_h.map_or(vh, |m| artifact_stage_height(bh * self.viewport.zoom, m));
            self.viewport.clamp_pan(bw, bh, vw, next_vh);
        }
    }
}

/// Computes exact CSS `(left, top, width, height)` for a cropped viewport raster overlay,
/// locking to `(img_px / scale_factor)` whenever the crop was not area-clamped.
pub fn cropped_image_display_box(
    crop: (f32, f32, f32, f32),
    effective_scale: f32,
    scale_factor: f32,
    img_px: (i32, i32),
) -> (f32, f32, f32, f32) {
    let (cx0, cy0, cw, ch) = crop;
    let dpr = scale_factor.clamp(1.0, 3.0);
    let (tw, th) = (
        (cw * effective_scale).max(1.0),
        (ch * effective_scale).max(1.0),
    );
    let (ew, eh) = (
        (tw * dpr).round().max(1.0) as i32,
        (th * dpr).round().max(1.0) as i32,
    );
    let w = if img_px.0 == ew {
        img_px.0 as f32 / dpr
    } else {
        tw
    };
    let h = if img_px.1 == eh {
        img_px.1 as f32 / dpr
    } else {
        th
    };
    (cx0 * effective_scale, cy0 * effective_scale, w, h)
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
}

fn zoom_btn_action(
    st: &Entity<ZoomStageState>,
    reclamp: bool,
    f: impl Fn(&mut ZoomPanState) + 'static,
) -> impl Fn(&mut App) + 'static {
    let st = st.clone();
    move |cx| {
        st.update(cx, |s, cx| {
            f(&mut s.viewport);
            if reclamp {
                s.reclamp_after_discrete_zoom();
            }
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
        zoom_btn_action(stage_state, true, move |v| v.zoom_out_from(effective_scale)),
        zoom_btn_action(stage_state, false, |v| v.reset_to_100()),
        zoom_btn_action(stage_state, true, move |v| v.zoom_in_from(effective_scale)),
        zoom_btn_action(stage_state, false, |v| v.reset_fit()),
    )
}

/// Renders an interactive zoom/pan viewport stage with `Ctrl+Wheel` zoom, clamped drag-to-pan,
/// double-click Fit reset, optional backdrop, and optional floating zoom overlay.
pub fn render_zoom_stage(
    opts: ZoomStageOptions,
    stage_state: &Entity<ZoomStageState>,
    content: AnyElement,
    backdrop: Option<AnyElement>,
    p: SagePalette,
    cx: &App,
) -> AnyElement {
    let (base_w, base_h) = opts.base_size;
    let (def_vw, def_vh) = opts.default_viewport;
    let (vp, bounds_cell) = {
        let st = stage_state.read(cx);
        st.last_clamp_ctx.set(Some((
            base_w,
            base_h,
            def_vw,
            def_vh,
            opts.max_stage_height_px,
        )));
        (st.viewport, st.bounds.clone())
    };
    let [s_scroll, s_down, s_move, s_up, s_out] = std::array::from_fn(|_| stage_state.clone());
    let (b_scroll, b_move) = (bounds_cell.clone(), bounds_cell.clone());
    let overlay = opts.show_floating_controls.then(|| {
        div()
            .absolute()
            .bottom(px(8.0))
            .right(px(8.0))
            .shadow_sm()
            .child(render_stage_zoom_controls(
                &opts.id,
                stage_state,
                opts.effective_scale,
                p,
                cx,
            ))
    });

    let stage_dbg = format!("{}-stage", opts.id);
    let stage = div()
        .id(SharedString::from(stage_dbg.clone()))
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
        .when(vp.dragging, |d| d.cursor_grabbing())
        .when(!vp.dragging, |d| d.cursor_grab())
        .on_scroll(move |ev: &ScrollEvent, _, cx| {
            let bounds = b_scroll.get();
            let (vw, vh) = stage_viewport_size(bounds, (def_vw, def_vh));
            if ev.modifiers.control || ev.modifiers.platform {
                let d = scroll_event_zoom_lines(ev);
                let cursor_offset = bounds.map(|b| {
                    (
                        f32::from(ev.position.x)
                            - (f32::from(b.origin.x) + f32::from(b.size.width) * 0.5),
                        f32::from(ev.position.y)
                            - (f32::from(b.origin.y) + f32::from(b.size.height) * 0.5),
                    )
                });
                s_scroll.update(cx, |s, cx| {
                    if let Some(max_h) = opts.max_stage_height_px {
                        let next_vh = s.viewport.apply_wheel_zoom_with_stage_height(
                            d,
                            opts.effective_scale,
                            cursor_offset,
                            vh,
                            |z| artifact_stage_height(base_h * z, max_h),
                        );
                        s.viewport
                            .clamp_pan_growing_stage(base_w, base_h, vw, next_vh);
                    } else {
                        s.viewport
                            .apply_wheel_zoom_from(d, opts.effective_scale, cursor_offset);
                        s.viewport.clamp_pan(base_w, base_h, vw, vh);
                    }
                    cx.notify();
                });
                cx.stop_propagation();
                return;
            }
            let (raw_dx, raw_dy) = match ev.delta {
                gpui::ScrollDelta::Lines(pt) => (pt.x * 48.0, pt.y * 48.0),
                gpui::ScrollDelta::Pixels(pt) => (f32::from(pt.x), f32::from(pt.y)),
            };
            let panned = s_scroll.update(cx, |s, cx| {
                if s.viewport.fit_mode {
                    return false;
                }
                let (cw, ch) = (base_w * s.viewport.zoom, base_h * s.viewport.zoom);
                let over_x = cw > vw + 1.0;
                let over_y = ch > vh + 1.0;
                if !over_x && !over_y {
                    return false;
                }
                let (dx, dy) = if ev.modifiers.shift || (over_x && !over_y && raw_dx.abs() < 0.5) {
                    (raw_dy + raw_dx, 0.0)
                } else {
                    (raw_dx, raw_dy)
                };
                let moved = s.viewport.pan_by(dx, dy, base_w, base_h, vw, vh);
                if moved {
                    cx.notify();
                }
                moved
            });
            if panned {
                cx.stop_propagation();
            }
        })
        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
            s_down.update(cx, |s, cx| {
                if ev.click_count >= 2 {
                    s.viewport.reset_fit();
                    s.bump_discrete_zoom();
                } else {
                    s.viewport
                        .begin_drag(f32::from(ev.position.x), f32::from(ev.position.y));
                }
                cx.notify();
            });
            cx.stop_propagation();
        })
        .on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
            if ev.pressed_button == Some(MouseButton::Left) {
                let (vw, vh) = stage_viewport_size(b_move.get(), (def_vw, def_vh));
                s_move.update(cx, |s, cx| {
                    if s.viewport.dragging {
                        let (px, py) = (f32::from(ev.position.x), f32::from(ev.position.y));
                        s.viewport.update_drag(px, py, base_w, base_h, vw, vh);
                        cx.notify();
                    }
                });
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| end_stage_drag(&s_up, cx))
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
            end_stage_drag(&s_out, cx)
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
                .child(content),
        )
        .when_some(overlay, |d, ov| d.child(ov));

    stage.into_any_element()
}

/// Paints an exact-DPI or visible-region-cropped image inside a `(display_w, display_h)` box,
/// shared by both framed Artifact Pane and Expand Lightbox stages.
pub fn render_viewport_image_box(
    debug_id: String,
    src: ImageSource,
    display_size: (f32, f32),
    crop: Option<(f32, f32, f32, f32)>,
    effective_scale: f32,
    scale_factor: f32,
    img_px: Option<(i32, i32)>,
) -> AnyElement {
    if let Some(crop) = crop {
        let (lx, ly, cw, ch) = cropped_image_display_box(
            crop,
            effective_scale,
            scale_factor,
            img_px.unwrap_or((0, 0)),
        );
        div()
            .debug_selector(move || debug_id.clone())
            .relative()
            .w(px(display_size.0))
            .h(px(display_size.1))
            .flex_shrink_0()
            .child(
                div()
                    .absolute()
                    .left(px(lx))
                    .top(px(ly))
                    .w(px(cw))
                    .h(px(ch))
                    .child(img(src).size_full().object_fit(ObjectFit::Contain)),
            )
            .into_any_element()
    } else {
        img(src)
            .debug_selector(move || debug_id.clone())
            .w(px(display_size.0))
            .h(px(display_size.1))
            .flex_shrink_0()
            .object_fit(ObjectFit::Contain)
            .into_any_element()
    }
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
    let pic = render_viewport_image_box(
        format!("{id}-stage-img"),
        ImageSource::Render(entry.render_image),
        (plan.display_w, plan.display_h),
        entry.crop,
        plan.shown_scale,
        vspec.scale_factor,
        Some((sz.width.0, sz.height.0)),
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
        },
        stage_state,
        pic,
        None,
        p,
        cx,
    )
}
