//! Frameless minimal Codex-style `DiagramCanvas` for Mermaid and raw SVG diagrams across
//! Chat replies, the Artifact pane, and Fullscreen Lightbox.

use gpui::{
    AnyElement, App, Bounds, Entity, ImageSource, Pixels, SharedString, Size, ViewElement, Window,
    div, prelude::*, px,
};
use gpui_component::{h_flex, v_flex};

pub use super::canvas_header::{DiagramCanvasOptions, DiagramCanvasState, DiagramMode};
use super::canvas_header::{
    HoverControlsCtx, render_diagram_fallback, render_diagram_source_body, render_hover_controls,
};
use super::canvas_menu::{DiagramMenuCtx, render_diagram_more_popover};
use super::card::{DiagramEntryState, DiagramRasterSpec, cached_diagram};
use super::diagram_stage::{ArtifactZoomStageSpec, render_diagram_zoom_stage};
use super::highlight::ScrollbarMode;
use super::normalize::{
    BOLD_SMALL_TEXT_SCALE_THRESHOLD, HOVER_GUTTER_H, MAX_INLINE_DISPLAY_EDGE,
    compute_inline_display_size, inline_placeholder_height,
};
use super::svg_safe::MAX_DISPLAY_H;
use super::text_overlay::render_image_with_optional_overlay;
use super::viewport_pool::{
    ViewportRasterRequest, compute_artifact_stage_plan, release_viewport_raster,
    viewport_raster_for_stage,
};
use super::zoom_stage::ZoomStageState;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

const VIEWPORT_PREFETCH_Y_PX: f32 = 240.0;
const VIEWPORT_PREFETCH_X_PX: f32 = 120.0;
const DEFAULT_CARD_WIDTH_PX: f32 = 680.0;

/// Returns `true` when painted diagram bounds intersect the visible window viewport (with a
/// small vertical prefetch margin so scrolling feels seamless without rasterizing off-screen turns).
pub fn is_diagram_bounds_visible(bounds: Bounds<Pixels>, viewport: Size<Pixels>) -> bool {
    let top = f32::from(bounds.origin.y);
    let bottom = top + f32::from(bounds.size.height);
    let left = f32::from(bounds.origin.x);
    let right = left + f32::from(bounds.size.width);
    let vh = f32::from(viewport.height);
    let vw = f32::from(viewport.width);
    bottom >= -VIEWPORT_PREFETCH_Y_PX
        && top <= vh + VIEWPORT_PREFETCH_Y_PX
        && right >= -VIEWPORT_PREFETCH_X_PX
        && left <= vw + VIEWPORT_PREFETCH_X_PX
}

struct DiagramCanvasView {
    opts: DiagramCanvasOptions,
    state: Entity<WorkbenchState>,
    palette: SagePalette,
}

impl RenderOnce for DiagramCanvasView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (p, raw, id) = (self.palette, self.opts.is_raw_svg, self.opts.id.clone());
        let max_h = self.opts.canvas_height_px.clamp(200.0, MAX_DISPLAY_H);
        let canvas_state =
            window.use_keyed_state(SharedString::from(format!("dc-mode-{id}")), cx, |_, _| {
                let mut st = DiagramCanvasState::default();
                if let Some((w, h)) =
                    super::measure_diagram_natural_size(&self.opts.source, raw, p.is_dark)
                {
                    st.last_height_px = inline_placeholder_height(w, h, max_h, self.opts.frameless);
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
            let res = cached_diagram(&self.opts.source, p.is_dark, raw, spec, &self.state, cx);
            if let DiagramEntryState::Ready(Ok(ref entry)) = res {
                let target_h = inline_placeholder_height(
                    entry.width,
                    entry.height,
                    max_h,
                    self.opts.frameless,
                );
                if (target_h - last_height_px).abs() > 1.0 {
                    canvas_state.update(cx, |s, _| s.last_height_px = target_h);
                }
            }
            res
        } else {
            DiagramEntryState::Pending
        };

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
            let prev = bounds_slot.replace(Some(bounds));
            let now_vis = is_diagram_bounds_visible(bounds, viewport);
            let prev_vis = was_visible.replace(now_vis);
            if (prev.is_none() && now_vis) || (!prev_vis && now_vis) {
                let notify_target = weak.clone();
                window.defer(cx, move |_, cx| {
                    if let Some(ent) = notify_target.upgrade() {
                        ent.update(cx, |_, cx| cx.notify());
                    }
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
    match ctx.rendered {
        DiagramEntryState::Pending => h_flex()
            .debug_selector({
                let s = format!("{id}-diag-pending");
                move || s.clone()
            })
            .w_full()
            .h(px((ctx.last_height_px
                - if opts.frameless { HOVER_GUTTER_H } else { 0.0 })
            .clamp(1.0, MAX_INLINE_DISPLAY_EDGE)))
            .justify_center()
            .items_center()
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
                    .debug_selector({
                        let s = format!("{id}-diag-wide-hscroll");
                        move || s.clone()
                    })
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
                div()
                    .debug_selector({
                        let s = format!("{id}-diag-centered");
                        move || s.clone()
                    })
                    .w_full()
                    .flex()
                    .justify_center()
                    .items_center()
                    .child(pic)
                    .into_any_element()
            }
        }
        DiagramEntryState::Ready(Ok(entry)) => {
            let k = super::card::make_diagram_cache_key(
                &opts.source,
                p.is_dark,
                opts.is_raw_svg,
                spec.scale_factor,
            );
            let ck = k.0 ^ u64::from(opts.is_raw_svg) ^ (u64::from(p.is_dark) << 1);
            if ctx.stage_state.read(cx).interaction.content_key != ck {
                ctx.stage_state
                    .update(cx, |s, _| s.interaction.sync_content_key(ck));
            }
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
                measured_w,
                opts.canvas_height_px,
                ctx.col_w,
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
                    if let Some(ent) = weak_stage.upgrade() {
                        ent.update(cx, |_, cx| cx.notify());
                    }
                },
                cx,
            )
            .unwrap_or(entry);
            let max_stage_h = opts.canvas_height_px.clamp(200.0, MAX_DISPLAY_H);
            render_diagram_zoom_stage(
                id,
                shown,
                ArtifactZoomStageSpec {
                    vspec,
                    plan,
                    max_stage_h,
                },
                ctx.stage_state,
                p,
                cx,
            )
        }
        DiagramEntryState::Deferred => render_diagram_fallback(opts, spec, None, ctx.cs, ctx.wb, p),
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
