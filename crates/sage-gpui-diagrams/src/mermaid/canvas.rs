use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Entity, ImageSource, Pixels, SharedString, Size, ViewElement, Window,
    div, prelude::*, px,
};
use gpui_component::{h_flex, v_flex};

pub use super::canvas_header::DiagramCanvasOptions;
use super::canvas_header::{DiagramCanvasState, DiagramCard, DiagramMode, HOVER_GUTTER_H};
use super::card::{DiagramEntryState, cached_diagram};
use super::chosen_zoom::StagePlace;
use super::finished::DiagramId;
use super::highlight::{HScrollHeight, ScrollbarMode, axis_locked_hscroll_box};
use super::normalize::{
    BOLD_SMALL_TEXT_SCALE_THRESHOLD, MAX_INLINE_DISPLAY_EDGE, compute_inline_display_size,
};
use super::raster::{CachedDiagram, DiagramRasterSpec};
use super::text_overlay::{ViewportImageCrop, render_image_with_optional_overlay};
use super::viewport_pool::{
    ViewportRasterRequest, compute_artifact_stage_plan, release_viewport_rasters_of,
    viewport_raster_for_stage,
};
use super::zoom_pan::stage_height;
use super::zoom_stage::{ZoomStageOptions, ZoomStageState, render_zoom_stage_full};
use sage_gpui_core::loading::loading_line;
use sage_gpui_core::scroll_owner::keep_text_in_place;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::SagePalette;

const VIEWPORT_PREFETCH_Y_PX: f32 = 240.0;
const VIEWPORT_PREFETCH_X_PX: f32 = 120.0;
const DEFAULT_CARD_WIDTH_PX: f32 = 680.0;

fn is_diagram_bounds_visible(bounds: Bounds<Pixels>, viewport: Size<Pixels>) -> bool {
    let shows = |start: Pixels, side: Pixels, room: Pixels, prefetch: f32| {
        start + side >= px(-prefetch) && start <= room + px(prefetch)
    };
    let (at, size) = (bounds.origin, bounds.size);
    shows(at.y, size.height, viewport.height, VIEWPORT_PREFETCH_Y_PX)
        && shows(at.x, size.width, viewport.width, VIEWPORT_PREFETCH_X_PX)
}

const RIGHT_PANE_CHROME_H: f32 = 270.0;
const RIGHT_PANE_MAX_STAGE_H: f32 = 760.0;

fn stage_heights(opts: &DiagramCanvasOptions, viewport_h: f32) -> (f32, f32) {
    let base = opts.max_height();
    if opts.frameless || !opts.fill_pane_height {
        (120.0, base)
    } else {
        let room = viewport_h - RIGHT_PANE_CHROME_H;
        (180.0, room.clamp(base, RIGHT_PANE_MAX_STAGE_H))
    }
}

fn shown_height(opts: &DiagramCanvasOptions, w: f32, h: f32, viewport_h: f32) -> f32 {
    if opts.frameless {
        compute_inline_display_size(w, h).1 + HOVER_GUTTER_H
    } else {
        stage_height(h, stage_heights(opts, viewport_h))
    }
}

struct DiagramCanvasView {
    opts: DiagramCanvasOptions,
    state: Entity<WorkbenchState>,
    palette: SagePalette,
}

impl RenderOnce for DiagramCanvasView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (opts, p) = (&self.opts, self.palette);
        let (id, raw, frameless) = (&opts.id, opts.is_raw_svg, opts.frameless);
        let keyed = |name: &str| SharedString::from(format!("dc-{name}-{id}"));
        let viewport = window.viewport_size();
        let viewport_h = f32::from(viewport.height);
        let canvas = window.use_keyed_state(keyed("mode"), cx, |_, cx| {
            let canvas = cx.entity_id();
            cx.on_release(move |_, cx| release_viewport_rasters_of(canvas, cx))
                .detach();
            let size = super::known_diagram_size(&opts.source, raw, p.is_dark);
            DiagramCanvasState {
                mode: DiagramMode::Diagram,
                menu_open: false,
                annotate_mode: false,
                bounds: Rc::default(),
                more_btn_bounds: Rc::default(),
                was_visible: Rc::default(),
                last_height_px: size.map_or(220.0, |(w, h)| shown_height(opts, w, h, viewport_h)),
                picture_in_view: None,
            }
        });
        let place = StagePlace {
            chat: self.state.read(cx).active_chat_id.clone(),
            stage: id.clone(),
        };
        let chat = place.chat.as_deref().unwrap_or_default();
        let stage_key = SharedString::from(format!("dc-stage-{chat}-{id}"));
        let stage =
            window.use_keyed_state(stage_key, cx, |_, cx| ZoomStageState::kept_at(place, cx));
        let (mode, menu_open, bounds) = {
            let canvas = canvas.read(cx);
            (canvas.mode, canvas.menu_open, canvas.bounds.get())
        };
        let in_view = bounds.is_some_and(|bounds| is_diagram_bounds_visible(bounds, viewport));
        let shows_diagram = mode == DiagramMode::Diagram && in_view;
        let spec = DiagramRasterSpec {
            scale_factor: window.scale_factor(),
        };

        let entry = if shows_diagram {
            cached_diagram(&opts.source, p.is_dark, raw, spec, &self.state, cx)
        } else {
            DiagramEntryState::Pending
        };
        if !frameless && entry.drawn().is_none() {
            release_viewport_rasters_of(canvas.entity_id(), cx);
        }
        let (waiting_h, shown_h) = canvas.update(cx, |canvas, _| {
            let waiting_h = canvas.last_height_px;
            let drawn = entry.drawn();
            canvas.picture_in_view = drawn.map(|drawn| drawn.render_image.clone());
            if let Some(drawn) = drawn {
                canvas.last_height_px = shown_height(opts, drawn.width, drawn.height, viewport_h);
            }
            (waiting_h, canvas.last_height_px)
        });
        if let Some((scope, scroll)) = &opts.scrolls_in
            && bounds.is_some_and(|bounds| bounds.top() < scroll.bounds().top())
        {
            keep_text_in_place(*scope, scroll, px(shown_h - waiting_h), cx);
        }

        let card = DiagramCard {
            opts,
            entry,
            spec,
            canvas: &canvas,
            state: &self.state,
            palette: p,
        };
        let body = match mode {
            DiagramMode::Source => card.render_source(window, cx),
            DiagramMode::Diagram if in_view => {
                let width = bounds.map(|bounds| f32::from(bounds.size.width));
                let width = width.filter(|width| *width >= 160.0);
                let width = width.unwrap_or(DEFAULT_CARD_WIDTH_PX);
                card.render_diagram(width, waiting_h, &stage, window, cx)
            }
            DiagramMode::Diagram => div()
                .w_full()
                .h(px(waiting_h.clamp(
                    HOVER_GUTTER_H,
                    MAX_INLINE_DISPLAY_EDGE + HOVER_GUTTER_H,
                )))
                .into_any_element(),
        };
        let group = SharedString::from(format!("diag-grp-{id}"));
        let has_controls = in_view || mode == DiagramMode::Source;
        let controls = has_controls.then(|| card.render_controls(group.clone(), cx));
        let menu = menu_open.then(|| card.render_menu(mode, window, cx));

        let wrap = v_flex()
            .id(SharedString::from(format!("{id}-wrap")))
            .group(group)
            .relative()
            .w_full()
            .child(visibility_bounds_tracker(&canvas, viewport, cx));
        let wrap = if frameless {
            wrap.pb(px(8.0))
                .items_center()
                .children(controls)
                .child(body)
        } else {
            wrap.rounded(px(10.0))
                .bg(p.subcard)
                .border_1()
                .border_color(p.hairline)
                .overflow_hidden()
                .child(body)
                .children(controls)
        };
        wrap.children(menu)
    }
}

fn visibility_bounds_tracker(
    canvas: &Entity<DiagramCanvasState>,
    viewport: Size<Pixels>,
    cx: &App,
) -> AnyElement {
    let st = canvas.read(cx);
    let bounds_slot = st.bounds.clone();
    let was_visible = st.was_visible.clone();
    let weak = canvas.downgrade();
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

impl DiagramCard<'_> {
    fn render_diagram(
        &self,
        width: f32,
        last_height: f32,
        stage: &Entity<ZoomStageState>,
        window: &Window,
        cx: &mut App,
    ) -> AnyElement {
        let (id, p) = (&self.opts.id, self.palette);
        let gutter = if self.opts.frameless {
            HOVER_GUTTER_H
        } else {
            0.0
        };
        let waiting_h = px((last_height - gutter).clamp(1.0, MAX_INLINE_DISPLAY_EDGE));
        match &self.entry {
            DiagramEntryState::Pending => loading_line(
                SharedString::from(format!("{id}-diag-spin")),
                "Rendering diagram…",
                &p,
            )
            .debug_selector(|| format!("{id}-diag-pending"))
            .w_full()
            .h(waiting_h)
            .justify_center()
            .into_any_element(),
            DiagramEntryState::Ready(Ok(drawn)) if self.opts.frameless => {
                self.render_inline(drawn, width)
            }
            DiagramEntryState::Ready(Ok(drawn)) => {
                self.render_on_stage(drawn, width, stage, window, cx)
            }
            DiagramEntryState::Deferred => v_flex()
                .min_h(waiting_h)
                .justify_center()
                .child(self.render_fallback(None))
                .into_any_element(),
            DiagramEntryState::Ready(Err(reason)) => self.render_fallback(Some(reason)),
        }
    }

    fn render_inline(&self, drawn: &CachedDiagram, width: f32) -> AnyElement {
        let id = &self.opts.id;
        let (w, h) = compute_inline_display_size(drawn.width, drawn.height);
        let scale = (w / drawn.width.max(1.0)).min(h / drawn.height.max(1.0));
        let bold = scale < BOLD_SMALL_TEXT_SCALE_THRESHOLD;
        let picture = render_image_with_optional_overlay(
            format!("{id}-diag-img"),
            ImageSource::Render(drawn.render_image.clone()),
            (w, h),
            None,
            drawn.text_overlay.clone().map(|overlay| (overlay, bold)),
        );
        if w <= width + 1.0 {
            return h_flex()
                .debug_selector(|| format!("{id}-diag-centered"))
                .w_full()
                .justify_center()
                .child(picture)
                .into_any_element();
        }
        div()
            .debug_selector(|| format!("{id}-diag-wide-hscroll"))
            .w_full()
            .child(axis_locked_hscroll_box(
                format!("{id}-diag-hscroll"),
                HScrollHeight::Auto,
                None,
                0.0,
                Some(ScrollbarMode::Always),
                picture,
            ))
            .into_any_element()
    }

    fn render_on_stage(
        &self,
        drawn: &CachedDiagram,
        width: f32,
        stage: &Entity<ZoomStageState>,
        window: &Window,
        cx: &mut App,
    ) -> AnyElement {
        let (opts, id, dark) = (self.opts, &self.opts.id, self.palette.is_dark);
        let heights = stage_heights(opts, f32::from(window.viewport_size().height));
        let shown = DiagramId::of(&opts.source, opts.is_raw_svg, dark);
        let size = (drawn.width, drawn.height);
        let (viewport, discrete_click, stage_w) = stage.update(cx, |stage, _| {
            let known = stage.bounds.get();
            let stage_w = known.map_or(width, |bounds| f32::from(bounds.size.width));
            let stage_w = stage_w.max(184.0);
            stage.show(shown, size, stage_w, heights);
            (stage.viewport, stage.take_step(), stage_w)
        });
        let (spec, plan) =
            compute_artifact_stage_plan(viewport, stage_w, heights, size, self.spec.scale_factor);
        let redrawn = stage.downgrade();
        let shown = viewport_raster_for_stage(
            ViewportRasterRequest {
                stage_id: id,
                canvas: self.canvas.entity_id(),
                src: &opts.source,
                raw: opts.is_raw_svg,
                dark,
                spec,
                plan,
                discrete_click,
            },
            self.state,
            move |cx| _ = redrawn.update(cx, |_, cx| cx.notify()),
            cx,
        );
        let shown = shown.unwrap_or_else(|| drawn.clone());
        let pixels = shown.render_image.size(0);
        let crop = shown.crop.map(|rect| ViewportImageCrop {
            rect,
            effective_scale: plan.shown_scale,
            scale_factor: spec.scale_factor,
            img_px: (pixels.width.0, pixels.height.0),
        });
        let overlay = shown.text_overlay;
        let picture = render_image_with_optional_overlay(
            format!("{id}-stage-img"),
            ImageSource::Render(shown.render_image),
            (plan.display_w, plan.display_h),
            crop,
            overlay.map(|overlay| (overlay, plan.bold_small_text)),
        );
        let options = ZoomStageOptions {
            id: id.clone(),
            height: Some(spec.stage_h),
            heights: Some(heights),
            base_size: (shown.width.max(1.0), shown.height.max(1.0)),
            default_viewport: (spec.stage_w, spec.stage_h),
            shown_scale: plan.shown_scale,
            hit_index: shown.hit_index,
            backdrop: None,
        };
        let annotate_mode = self.canvas.read(cx).annotate_mode;
        render_zoom_stage_full(
            options,
            opts.node_hooks.clone(),
            annotate_mode,
            stage,
            picture,
            self.palette,
            window,
            cx,
        )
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
