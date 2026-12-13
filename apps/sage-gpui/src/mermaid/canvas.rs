//! Reusable interactive `DiagramCanvas` for Mermaid and raw SVG diagrams across Chat cards,
//! the Artifact pane, and Fullscreen Lightbox.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, ImageSource, ObjectFit, SharedString, ViewElement, Window, div, img,
    prelude::*, px,
};
use gpui_component::{ActiveTheme as _, v_flex};

use super::canvas_header::render_canvas_header;
pub use super::canvas_header::{DiagramCanvasOptions, DiagramCanvasState, DiagramMode};
use super::card::{CachedDiagram, EntryState, cached_diagram};
use super::highlight::{highlight_code_lines, render_highlighted_code_list};
use super::normalize::compute_diagram_display_layout;
use super::svg_safe::MAX_DISPLAY_H;
use super::zoom_stage::{ZoomStageOptions, ZoomStageState, render_zoom_stage};
use crate::state::WorkbenchState;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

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
        let mode = canvas_state.read(cx).mode;
        let rendered = cached_diagram(&self.opts.source, p.is_dark, raw, &self.state, cx);
        let badge = if raw { "SVG" } else { "Mermaid" };
        let kind_label = match &rendered {
            EntryState::Pending => "Rendering",
            EntryState::Ready(Ok(_)) if raw => "Vector",
            EntryState::Ready(Ok(e)) if e.kind == "Mermaid" => "Diagram",
            EntryState::Ready(Ok(e)) => e.kind,
            EntryState::Ready(Err(_)) => "Source",
        };
        let header = render_canvas_header(
            &self.opts,
            badge,
            kind_label,
            mode,
            &rendered,
            &canvas_state,
            &self.state,
            p,
        );
        let body = match mode {
            DiagramMode::Source => render_source_body(
                &id,
                &self.opts.source,
                raw,
                self.opts.canvas_height_px,
                &canvas_state,
                p,
                cx,
            ),
            DiagramMode::Diagram => {
                render_diagram_body(&id, &self.opts, rendered, &stage_state, p, cx)
            }
        };
        v_flex()
            .w_full()
            .rounded(px(10.0))
            .bg(p.subcard)
            .border_1()
            .border_color(p.hairline)
            .overflow_hidden()
            .child(header)
            .child(body)
    }
}

fn render_diagram_body(
    id: &str,
    opts: &DiagramCanvasOptions,
    rendered: EntryState,
    stage_state: &Entity<ZoomStageState>,
    p: SagePalette,
    cx: &App,
) -> AnyElement {
    match rendered {
        EntryState::Pending => div()
            .w_full()
            .h(px(120.0))
            .flex()
            .justify_center()
            .items_center()
            .text_xs()
            .text_color(p.text_muted)
            .child("Rendering diagram...")
            .into_any_element(),
        EntryState::Ready(Ok(entry)) => {
            render_stage(id, opts.canvas_height_px, entry, stage_state, p, cx)
        }
        EntryState::Ready(Err(reason)) => v_flex()
            .w_full()
            .gap(px(8.0))
            .p(px(10.0))
            .child(div().text_xs().text_color(p.text_muted).child(reason))
            .child(
                div()
                    .w_full()
                    .p(px(10.0))
                    .rounded(px(6.0))
                    .bg(p.card)
                    .border_1()
                    .border_color(p.hairline)
                    .font_family(MONO_FONT_FAMILY)
                    .text_xs()
                    .text_color(p.text_secondary)
                    .child(opts.source.clone()),
            )
            .into_any_element(),
    }
}

const STAGE_FIT_PAD_PX: f32 = 12.0;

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

fn render_source_body(
    id: &str,
    source: &str,
    is_raw_svg: bool,
    max_h: f32,
    cs: &Entity<DiagramCanvasState>,
    p: SagePalette,
    cx: &mut App,
) -> AnyElement {
    let mut h = DefaultHasher::new();
    source.hash(&mut h);
    let hash = h.finish();
    let (lines, max_chars) = {
        let existing = cs
            .read(cx)
            .cached_source
            .as_ref()
            .and_then(|(k, d, l, m)| (*k == hash && *d == p.is_dark).then(|| (l.clone(), *m)));
        if let Some(hit) = existing {
            hit
        } else {
            let lang = if is_raw_svg { "xml" } else { "mermaid" };
            let (hl_lines, mc, _) =
                highlight_code_lines(source, lang, cx.theme().highlight_theme.as_ref());
            let arc = Arc::new(hl_lines);
            cs.update(cx, |s, _| {
                s.cached_source = Some((hash, p.is_dark, arc.clone(), mc));
            });
            (arc, mc)
        }
    };
    render_highlighted_code_list(format!("{id}-src"), lines, max_chars, Some(max_h), p)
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
