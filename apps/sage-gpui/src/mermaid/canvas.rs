//! Frameless minimal Codex-style `DiagramCanvas` for Mermaid and raw SVG diagrams across
//! Chat replies, the Artifact pane, and Fullscreen Lightbox.

use gpui::{
    AnyElement, App, Bounds, Entity, ImageSource, Pixels, SharedString, Size, ViewElement, Window,
    div, prelude::*, px,
};
use gpui_component::{h_flex, v_flex};

pub use super::canvas_header::{DiagramCanvasOptions, DiagramCanvasState, DiagramMode};
use super::canvas_header::{
    HOVER_GUTTER_H, HoverControlsCtx, render_diagram_fallback, render_diagram_source_body,
    render_hover_controls,
};
use super::canvas_menu::{DiagramMenuCtx, render_diagram_more_popover};
use super::card::{DiagramEntryState, cached_diagram};
use super::highlight::ScrollbarMode;
use super::normalize::{
    BOLD_SMALL_TEXT_SCALE_THRESHOLD, MAX_INLINE_DISPLAY_EDGE, STAGE_PAD_PX,
    compute_inline_display_size,
};
use super::raster::DiagramRasterSpec;
use super::text_overlay::{ViewportImageCrop, render_image_with_optional_overlay};
use super::viewport_pool::{
    ViewportRasterRequest, compute_artifact_stage_plan, release_viewport_raster,
    viewport_raster_for_stage,
};
use super::viewport_raster::DiagramId;
use super::zoom_pan::artifact_stage_height;
use super::zoom_stage::{ZoomStageOptions, ZoomStageState, render_zoom_stage};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

const VIEWPORT_PREFETCH_Y_PX: f32 = 240.0;
const VIEWPORT_PREFETCH_X_PX: f32 = 120.0;
const DEFAULT_CARD_WIDTH_PX: f32 = 680.0;

/// Returns `true` when painted diagram bounds intersect the visible window viewport (with a
/// small vertical prefetch margin so scrolling feels seamless without rasterizing off-screen turns).
pub fn is_diagram_bounds_visible(bounds: Bounds<Pixels>, viewport: Size<Pixels>) -> bool {
    let shows = |start: Pixels, side: Pixels, room: Pixels, prefetch: f32| {
        start + side >= px(-prefetch) && start <= room + px(prefetch)
    };
    let (at, size) = (bounds.origin, bounds.size);
    shows(at.y, size.height, viewport.height, VIEWPORT_PREFETCH_Y_PX)
        && shows(at.x, size.width, viewport.width, VIEWPORT_PREFETCH_X_PX)
}

fn shown_height(opts: &DiagramCanvasOptions, w: f32, h: f32) -> f32 {
    if opts.frameless {
        compute_inline_display_size(w, h).1 + HOVER_GUTTER_H
    } else {
        artifact_stage_height(h, opts.canvas_height_px)
    }
}

struct DiagramCanvasView {
    opts: DiagramCanvasOptions,
    state: Entity<WorkbenchState>,
    palette: SagePalette,
}

impl RenderOnce for DiagramCanvasView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (p, raw, id) = (self.palette, self.opts.is_raw_svg, self.opts.id.clone());
        let canvas_state =
            window.use_keyed_state(SharedString::from(format!("dc-mode-{id}")), cx, |_, _| {
                let mut st = DiagramCanvasState::default();
                if let Some((w, h)) =
                    super::measure_diagram_natural_size(&self.opts.source, raw, p.is_dark)
                {
                    st.last_height_px = shown_height(&self.opts, w, h);
                }
                st
            });
        let stage_state =
            window.use_keyed_state(SharedString::from(format!("dc-stage-{id}")), cx, |_, _| {
                ZoomStageState::natural_100()
            });
        let (mode, menu_open, measured_bounds, last_height_px) = {
            let st = canvas_state.read(cx);
            (st.mode, st.menu_open, st.bounds.get(), st.last_height_px)
        };
        let viewport = window.viewport_size();
        let in_viewport = measured_bounds.is_some_and(|b| is_diagram_bounds_visible(b, viewport));
        let col_w = measured_bounds
            .map(|b| f32::from(b.size.width))
            .filter(|w| w.is_finite() && *w >= 160.0)
            .unwrap_or(DEFAULT_CARD_WIDTH_PX);
        let spec = DiagramRasterSpec {
            scale_factor: window.scale_factor(),
        };

        if !self.opts.frameless && (mode != DiagramMode::Diagram || !in_viewport) {
            release_viewport_raster(&id, cx);
        }

        let rendered = if mode == DiagramMode::Diagram && in_viewport {
            cached_diagram(&self.opts.source, p.is_dark, raw, spec, &self.state, cx)
        } else {
            DiagramEntryState::Pending
        };
        canvas_state.update(cx, |s, _| {
            s.picture_in_view = None;
            if let DiagramEntryState::Ready(Ok(entry)) = &rendered {
                s.picture_in_view = Some(entry.render_image.clone());
                s.last_height_px = shown_height(&self.opts, entry.width, entry.height);
            }
        });

        let body = match mode {
            DiagramMode::Source => render_diagram_source_body(
                &id,
                &self.opts.source,
                raw,
                self.opts.canvas_height_px,
                &canvas_state,
                p,
                cx,
            ),
            DiagramMode::Diagram if !in_viewport => div()
                .w_full()
                .h(px(last_height_px.clamp(
                    HOVER_GUTTER_H,
                    MAX_INLINE_DISPLAY_EDGE + HOVER_GUTTER_H,
                )))
                .into_any_element(),
            DiagramMode::Diagram => render_diagram_body(
                DiagramBodyCtx {
                    opts: &self.opts,
                    rendered: rendered.clone(),
                    spec,
                    col_w,
                    last_height_px,
                    cs: &canvas_state,
                    stage_state: &stage_state,
                    wb: &self.state,
                    palette: p,
                },
                cx,
            ),
        };

        let group = SharedString::from(format!("diag-grp-{id}"));
        let hover_controls = render_hover_controls(
            HoverControlsCtx {
                opts: &self.opts,
                group: group.clone(),
                menu_open,
                rendered: &rendered,
                cs: &canvas_state,
                wb: &self.state,
                palette: p,
            },
            cx,
        );
        let popover = menu_open.then(|| {
            render_diagram_more_popover(
                DiagramMenuCtx {
                    opts: &self.opts,
                    mode,
                    rendered: &rendered,
                    cs: &canvas_state,
                    wb: &self.state,
                    palette: p,
                },
                window,
                cx,
            )
        });

        let show_controls = in_viewport || mode == DiagramMode::Source;
        let tracker = visibility_bounds_tracker(&canvas_state, viewport, cx);
        let mut wrap = v_flex()
            .id(SharedString::from(format!("{id}-wrap")))
            .group(group)
            .relative()
            .w_full()
            .when(self.opts.frameless, |d| d.pb(px(8.0)).items_center())
            .when(!self.opts.frameless, |d| {
                d.rounded(px(10.0))
                    .bg(p.subcard)
                    .border_1()
                    .border_color(p.hairline)
                    .overflow_hidden()
            })
            .child(tracker);
        if self.opts.frameless {
            wrap = wrap
                .when(show_controls, |d| d.child(hover_controls))
                .child(body);
        } else {
            wrap = wrap
                .child(body)
                .when(show_controls, |d| d.child(hover_controls));
        }
        wrap.when_some(popover, |d, pop| d.child(pop))
    }
}

fn visibility_bounds_tracker(
    canvas_state: &Entity<DiagramCanvasState>,
    viewport: Size<Pixels>,
    cx: &App,
) -> AnyElement {
    let st = canvas_state.read(cx);
    let bounds_slot = st.bounds.clone();
    let was_visible = st.was_visible.clone();
    let weak = canvas_state.downgrade();
    gpui::canvas(
        move |bounds, window, cx| {
            bounds_slot.set(Some(bounds));
            let now_vis = is_diagram_bounds_visible(bounds, viewport);
            if !was_visible.replace(now_vis) && now_vis {
                let notify_target = weak.clone();
                window.defer(cx, move |_, cx| {
                    notify_target.update(cx, |_, cx| cx.notify()).ok();
                });
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

struct DiagramBodyCtx<'a> {
    opts: &'a DiagramCanvasOptions,
    rendered: DiagramEntryState,
    spec: DiagramRasterSpec,
    col_w: f32,
    last_height_px: f32,
    cs: &'a Entity<DiagramCanvasState>,
    stage_state: &'a Entity<ZoomStageState>,
    wb: &'a Entity<WorkbenchState>,
    palette: SagePalette,
}

fn render_diagram_body(ctx: DiagramBodyCtx<'_>, cx: &mut App) -> AnyElement {
    let (opts, id, spec, p) = (ctx.opts, &ctx.opts.id, ctx.spec, ctx.palette);
    let gutter = if opts.frameless { HOVER_GUTTER_H } else { 0.0 };
    let waiting_h = px((ctx.last_height_px - gutter).clamp(1.0, MAX_INLINE_DISPLAY_EDGE));
    match ctx.rendered {
        DiagramEntryState::Pending => h_flex()
            .debug_selector(|| format!("{id}-diag-pending"))
            .w_full()
            .h(waiting_h)
            .justify_center()
            .gap(px(6.0))
            .text_xs()
            .text_color(p.text_muted)
            .child(crate::loading::render_spinner(
                SharedString::from(format!("{id}-diag-spin")),
                crate::loading::SpinnerSize::Xs,
                p.text_muted,
                true,
            ))
            .child("Rendering diagram…")
            .into_any_element(),
        DiagramEntryState::Ready(Ok(entry)) if opts.frameless => {
            let (disp_w, disp_h) = compute_inline_display_size(entry.width, entry.height);
            let inline_scale = (disp_w / entry.width.max(1.0)).min(disp_h / entry.height.max(1.0));
            let bold = inline_scale < BOLD_SMALL_TEXT_SCALE_THRESHOLD;
            let pic = render_image_with_optional_overlay(
                format!("{id}-diag-img"),
                ImageSource::Render(entry.render_image),
                (disp_w, disp_h),
                None,
                entry.text_overlay.map(|ov| (ov, bold)),
            );
            if disp_w > ctx.col_w + 1.0 {
                div()
                    .debug_selector(|| format!("{id}-diag-wide-hscroll"))
                    .w_full()
                    .child(super::highlight::axis_locked_hscroll_box(
                        format!("{id}-diag-hscroll"),
                        super::highlight::HScrollHeight::Auto,
                        None,
                        0.0,
                        Some(ScrollbarMode::Always),
                        pic,
                    ))
                    .into_any_element()
            } else {
                h_flex()
                    .debug_selector(|| format!("{id}-diag-centered"))
                    .w_full()
                    .justify_center()
                    .child(pic)
                    .into_any_element()
            }
        }
        DiagramEntryState::Ready(Ok(entry)) => {
            let ck = Some(DiagramId::of(&opts.source, opts.is_raw_svg, p.is_dark));
            ctx.stage_state
                .update(cx, |s, _| s.interaction.sync_content_key(ck));
            let (vp, measured_w, discrete_click) = {
                let st = ctx.stage_state.read(cx);
                let prev = st.last_viewport_discrete_gen.replace(st.discrete_zoom_gen);
                (
                    st.viewport,
                    st.bounds.get().map(|b| f32::from(b.size.width)),
                    st.discrete_zoom_gen != prev,
                )
            };
            let (vspec, plan) = compute_artifact_stage_plan(
                vp,
                measured_w.map_or(ctx.col_w.max(480.0 + STAGE_PAD_PX * 2.0), |w| w.max(184.0)),
                opts.canvas_height_px,
                (entry.width, entry.height),
                spec.scale_factor,
            );
            let weak_stage = ctx.stage_state.downgrade();
            let shown = viewport_raster_for_stage(
                ViewportRasterRequest {
                    stage_id: id,
                    src: &opts.source,
                    raw: opts.is_raw_svg,
                    dark: p.is_dark,
                    spec: vspec,
                    plan,
                    discrete_click,
                },
                ctx.wb,
                move |cx| {
                    weak_stage.update(cx, |_, cx| cx.notify()).ok();
                },
                cx,
            )
            .unwrap_or(entry);
            let sz = shown.render_image.size(0);
            let crop = shown.crop.map(|rect| ViewportImageCrop {
                rect,
                effective_scale: plan.shown_scale,
                scale_factor: vspec.scale_factor,
                img_px: (sz.width.0, sz.height.0),
            });
            let pic = render_image_with_optional_overlay(
                format!("{id}-stage-img"),
                ImageSource::Render(shown.render_image),
                (plan.display_w, plan.display_h),
                crop,
                shown.text_overlay.map(|ov| (ov, plan.bold_small_text)),
            );
            render_zoom_stage(
                ZoomStageOptions {
                    id: id.clone(),
                    fixed_height_px: Some(vspec.stage_h),
                    max_stage_height_px: Some(opts.canvas_height_px),
                    base_size: (shown.width.max(1.0), shown.height.max(1.0)),
                    default_viewport: (vspec.stage_w, vspec.stage_h),
                    show_floating_controls: true,
                    fit_padding_px: STAGE_PAD_PX,
                    effective_scale: Some(plan.shown_scale),
                    hit_index: shown.hit_index,
                },
                ctx.stage_state,
                pic,
                None,
                p,
                cx,
            )
        }
        DiagramEntryState::Deferred => v_flex()
            .min_h(waiting_h)
            .justify_center()
            .child(render_diagram_fallback(opts, spec, None, ctx.cs, ctx.wb, p))
            .into_any_element(),
        DiagramEntryState::Ready(Err(reason)) => {
            render_diagram_fallback(opts, spec, Some(&reason), ctx.cs, ctx.wb, p)
        }
    }
}

pub fn render_diagram_canvas_with_options(
    opts: DiagramCanvasOptions,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    let palette = *p;
    ViewElement::new(DiagramCanvasView {
        opts,
        state,
        palette,
    })
    .into_any_element()
}

pub fn render_diagram_canvas(
    id: impl Into<String>,
    source: &str,
    is_raw_svg: bool,
    title: &str,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    let opts = DiagramCanvasOptions::artifact_pane(id, source, is_raw_svg, title);
    render_diagram_canvas_with_options(opts, state, p)
}

pub fn render_mermaid_card(
    id: impl Into<String>,
    src: &str,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    render_diagram_canvas_with_options(DiagramCanvasOptions::inline_chat(id, src, false), state, p)
}

pub fn render_svg_card(
    id: impl Into<String>,
    src: &str,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    render_diagram_canvas_with_options(DiagramCanvasOptions::inline_chat(id, src, true), state, p)
}
