//! Frameless minimal Codex-style `DiagramCanvas` for Mermaid and raw SVG diagrams across
//! Chat replies, the Artifact pane, and Fullscreen Lightbox.

use gpui::{
    AnyElement, App, Bounds, Entity, ImageSource, ObjectFit, Pixels, SharedString, Size,
    ViewElement, Window, div, img, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Sizable as _, h_flex, v_flex};

pub use super::canvas_header::{DiagramCanvasOptions, DiagramCanvasState, DiagramMode};
use super::canvas_header::{HoverControlsCtx, render_hover_controls};
use super::canvas_menu::{DiagramMenuCtx, render_diagram_more_popover};
use super::card::{
    CachedDiagram, DiagramEntryState, DiagramRasterSpec, cached_diagram, retry_cached_diagram,
};
use super::highlight::render_diagram_source_body;
use super::normalize::compute_diagram_display_layout;
use super::svg_safe::MAX_DISPLAY_H;
use super::zoom_stage::{ZoomStageOptions, ZoomStageState, render_zoom_stage};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

const VIEWPORT_PREFETCH_Y_PX: f32 = 240.0;
const VIEWPORT_PREFETCH_X_PX: f32 = 120.0;
const DEFAULT_CARD_WIDTH_PX: f32 = 680.0;
const STAGE_FIT_PAD_PX: f32 = 12.0;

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
        let canvas_state =
            window.use_keyed_state(SharedString::from(format!("dc-mode-{id}")), cx, |_, _| {
                DiagramCanvasState::default()
            });
        let stage_state =
            window.use_keyed_state(SharedString::from(format!("dc-stage-{id}")), cx, |_, _| {
                ZoomStageState::default()
            });
        let (mode, menu_open, measured_bounds, last_height_px) = {
            let st = canvas_state.read(cx);
            (st.mode, st.menu_open, st.bounds.get(), st.last_height_px)
        };
        let viewport = window.viewport_size();
        let in_viewport = measured_bounds.is_some_and(|b| is_diagram_bounds_visible(b, viewport));
        let card_w = measured_bounds
            .map(|b| f32::from(b.size.width))
            .filter(|w| w.is_finite() && *w >= 160.0)
            .unwrap_or(DEFAULT_CARD_WIDTH_PX)
            .min(960.0);
        let spec = DiagramRasterSpec {
            max_display_w: card_w,
            max_display_h: self.opts.canvas_height_px.clamp(200.0, MAX_DISPLAY_H),
            scale_factor: window.scale_factor(),
        };

        let rendered = if mode == DiagramMode::Diagram && in_viewport {
            let res = cached_diagram(&self.opts.source, p.is_dark, raw, spec, &self.state, cx);
            if let DiagramEntryState::Ready(Ok(ref entry)) = res {
                let target_h = inline_display_size(entry, card_w, spec.max_display_h).1 + 16.0;
                if (target_h - last_height_px).abs() > 4.0 {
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
                .h(px(last_height_px.clamp(120.0, MAX_DISPLAY_H)))
                .into_any_element(),
            DiagramMode::Diagram => render_diagram_body(
                DiagramBodyCtx {
                    opts: &self.opts,
                    rendered: rendered.clone(),
                    spec,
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

        let tracker = visibility_bounds_tracker(&canvas_state, viewport, cx);
        let container = v_flex()
            .id(SharedString::from(format!("{id}-wrap")))
            .group(group)
            .relative()
            .w_full()
            .when(self.opts.frameless, |d| d.py(px(8.0)).items_center())
            .when(!self.opts.frameless, |d| {
                d.rounded(px(10.0))
                    .bg(p.subcard)
                    .border_1()
                    .border_color(p.hairline)
                    .overflow_hidden()
            })
            .child(tracker)
            .child(body)
            .when(in_viewport || mode == DiagramMode::Source, |d| {
                d.child(hover_controls)
            })
            .when_some(popover, |d, pop| d.child(pop));
        container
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
            let width_jumped = prev.is_some_and(|p| {
                (f32::from(p.size.width) - f32::from(bounds.size.width)).abs() >= 64.0
            });
            if (prev.is_none() && now_vis) || (!prev_vis && now_vis) || (now_vis && width_jumped) {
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

fn inline_display_size(entry: &CachedDiagram, max_w: f32, max_h: f32) -> (f32, f32) {
    let (w, h) = (entry.width.max(1.0), entry.height.max(1.0));
    let fit = (max_w.max(160.0) / w).min(max_h.max(120.0) / h).min(1.0);
    ((w * fit).max(1.0), (h * fit).max(1.0))
}

struct DiagramBodyCtx<'a> {
    opts: &'a DiagramCanvasOptions,
    rendered: DiagramEntryState,
    spec: DiagramRasterSpec,
    cs: &'a Entity<DiagramCanvasState>,
    stage_state: &'a Entity<ZoomStageState>,
    wb: &'a Entity<WorkbenchState>,
    palette: SagePalette,
}

fn render_diagram_body(ctx: DiagramBodyCtx<'_>, cx: &App) -> AnyElement {
    let (opts, rendered, spec, cs, stage_state, wb, p) = (
        ctx.opts,
        ctx.rendered,
        ctx.spec,
        ctx.cs,
        ctx.stage_state,
        ctx.wb,
        ctx.palette,
    );
    let id = &opts.id;
    match rendered {
        DiagramEntryState::Pending => div()
            .w_full()
            .h(px(120.0))
            .flex()
            .justify_center()
            .items_center()
            .text_xs()
            .text_color(p.text_muted)
            .child("Rendering diagram...")
            .into_any_element(),
        DiagramEntryState::Ready(Ok(entry)) if opts.frameless => {
            let (disp_w, disp_h) =
                inline_display_size(&entry, spec.max_display_w, spec.max_display_h);
            div()
                .w_full()
                .flex()
                .justify_center()
                .items_center()
                .child(
                    img(ImageSource::Render(entry.render_image))
                        .w(px(disp_w))
                        .h(px(disp_h))
                        .max_w_full()
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element()
        }
        DiagramEntryState::Ready(Ok(entry)) => {
            render_stage(id, opts.canvas_height_px, entry, stage_state, p, cx)
        }
        DiagramEntryState::Deferred | DiagramEntryState::Ready(Err(_)) => {
            let (src, raw, dark, cs_retry, wb_retry) = (
                opts.source.clone(),
                opts.is_raw_svg,
                p.is_dark,
                cs.clone(),
                wb.clone(),
            );
            let cs_code = cs.clone();
            v_flex()
                .w_full()
                .py(px(28.0))
                .gap(px(10.0))
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_muted)
                        .child("Diagram could not be shown right now."),
                )
                .child(
                    h_flex()
                        .gap(px(8.0))
                        .items_center()
                        .child(
                            Button::new(SharedString::from(format!("{id}-show-diagram")))
                                .small()
                                .secondary()
                                .label("Show diagram")
                                .on_click(move |_, _, cx| {
                                    retry_cached_diagram(
                                        &src,
                                        dark,
                                        raw,
                                        spec.max_display_w,
                                        spec.scale_factor,
                                        cx,
                                    );
                                    cs_retry.update(cx, |_, cx| cx.notify());
                                    wb_retry.update(cx, |_, cx| cx.notify());
                                }),
                        )
                        .child(
                            Button::new(SharedString::from(format!("{id}-show-code-fb")))
                                .small()
                                .ghost()
                                .label("Show code")
                                .on_click(move |_, _, cx| {
                                    cs_code.update(cx, |s, cx| {
                                        s.mode = DiagramMode::Source;
                                        cx.notify();
                                    });
                                }),
                        ),
                )
                .into_any_element()
        }
    }
}

fn render_stage(
    id: &str,
    canvas_h: f32,
    entry: CachedDiagram,
    stage_state: &Entity<ZoomStageState>,
    p: SagePalette,
    cx: &App,
) -> AnyElement {
    let (vp, measured) = {
        let st = stage_state.read(cx);
        (st.viewport, st.bounds.get())
    };
    let (w, h) = (entry.width.max(1.0), entry.height.max(1.0));
    let stage_h = canvas_h.clamp(200.0, MAX_DISPLAY_H);
    let (avail_w, avail_h) = measured
        .map(|b| {
            (
                (f32::from(b.size.width) - STAGE_FIT_PAD_PX * 2.0).max(160.0),
                (f32::from(b.size.height) - STAGE_FIT_PAD_PX * 2.0).max(96.0),
            )
        })
        .unwrap_or((480.0, (stage_h - STAGE_FIT_PAD_PX * 2.0).max(96.0)));
    let layout = compute_diagram_display_layout(w, h, avail_w, avail_h, vp.fit_mode, vp.zoom);
    let pic = if vp.fit_mode && !layout.overflows_viewport {
        img(ImageSource::Render(entry.render_image))
            .size_full()
            .max_w(px(layout.display_width))
            .max_h(px(layout.display_height))
            .object_fit(ObjectFit::Contain)
            .into_any_element()
    } else {
        img(ImageSource::Render(entry.render_image))
            .w(px(layout.display_width))
            .h(px(layout.display_height))
            .flex_shrink_0()
            .object_fit(ObjectFit::Contain)
            .into_any_element()
    };
    render_zoom_stage(
        ZoomStageOptions {
            id: id.to_owned(),
            fixed_height_px: Some(stage_h),
            base_size: (layout.base_width, layout.base_height),
            default_viewport: (avail_w + STAGE_FIT_PAD_PX * 2.0, stage_h),
            show_floating_controls: true,
            fit_padding_px: STAGE_FIT_PAD_PX,
        },
        stage_state,
        pic,
        None,
        p,
        cx,
    )
}

pub fn render_diagram_canvas_with_options(
    opts: DiagramCanvasOptions,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    ViewElement::new(DiagramCanvasView {
        opts,
        state,
        palette: *p,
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
    render_diagram_canvas_with_options(
        DiagramCanvasOptions::artifact_pane(id, source, is_raw_svg, title),
        state,
        p,
    )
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
