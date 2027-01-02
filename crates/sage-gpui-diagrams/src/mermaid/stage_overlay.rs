use std::sync::Arc;

use gpui::{
    AnyElement, App, BorderStyle, Bounds, Font, FontWeight, Hsla, InteractiveElement as _,
    IntoElement as _, MouseMoveEvent, ParentElement as _, Pixels, SharedString, Styled as _,
    TextAlign, TextRun, TruncateFrom, Window, canvas, div, point, prelude::FluentBuilder as _, px,
    quad, size,
};

use super::hit_index::{DiagramHitIndex, should_show_hover_callout};
use super::node_annotations::{
    AnnotatedDiagramNode, DiagramNodeHooks, paint_node_annotation_badges,
};
use super::stage_callout::render_hover_callout;
use super::text_overlay::map_svg_point_to_box;
use sage_gpui_core::theme::{SagePalette, UI_FONT_FAMILY};

const PILL_H: f32 = 18.0;
const PILL_PAD_X: f32 = 6.0;
const PILL_FONT: Pixels = px(10.5);

#[expect(
    clippy::too_many_arguments,
    reason = "stage overlay builder needs hit index, hover, drag/fit/annotate flags, and hooks"
)]
pub(super) fn build_stage_overlays(
    hits: Option<&Arc<DiagramHitIndex>>,
    hovered_index: Option<(usize, (f32, f32))>,
    dragging: bool,
    fit_mode: bool,
    annotate_mode: bool,
    node_hooks: Option<&DiagramNodeHooks>,
    shown_scale: f32,
    stage_size: (f32, f32),
    p: SagePalette,
) -> (Option<AnyElement>, Option<AnyElement>) {
    let allow = annotate_mode || should_show_hover_callout(shown_scale);
    let hover = hovered_index.filter(|_| allow);
    let hovered = hits
        .map(Arc::as_ref)
        .zip(hover)
        .and_then(|(h, (idx, at))| Some((h.boxes.get(idx)?, at)))
        .filter(|_| !dragging);
    let hint = if annotate_mode && node_hooks.is_some() {
        Some("Click node to annotate")
    } else if fit_mode {
        Some("Click to focus 100%")
    } else {
        None
    };
    let callout = hovered.map(|(part, at)| render_hover_callout(part, at, stage_size, hint, p));
    let annotated = node_hooks.map(|h| Arc::clone(&h.annotated));
    let overlay = hits
        .cloned()
        .map(|h| render_stage_overlay(h, hover.map(|(i, _)| i), annotated, shown_scale, p));
    (callout, overlay)
}

pub(super) fn wrap_stage_controls(
    id: &str,
    group: SharedString,
    fit_mode: bool,
    controls: AnyElement,
    on_clear_hover: impl Fn(&MouseMoveEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .id(SharedString::from(format!("{id}-zpill-wrap")))
        .absolute()
        .bottom(px(8.0))
        .right(px(8.0))
        .shadow_sm()
        .when(fit_mode, |pill| {
            pill.opacity(0.68).group_hover(group, |p| p.opacity(1.0))
        })
        .on_mouse_move(on_clear_hover)
        .child(controls)
        .into_any_element()
}

pub(super) fn render_stage_overlay(
    hits: Arc<DiagramHitIndex>,
    hovered: Option<usize>,
    annotated: Option<Arc<Vec<AnnotatedDiagramNode>>>,
    shown_scale: f32,
    p: SagePalette,
) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |image, _, window, cx| {
            if image.size.width <= px(0.5) || image.size.height <= px(0.5) {
                return;
            }
            paint_subgraph_titles(&hits, image, shown_scale, p, window, cx);
            if let Some(notes) = annotated.as_deref() {
                paint_node_annotation_badges(&hits, notes, image, p, window, cx);
            }
            if let Some(part) = hovered.and_then(|index| hits.boxes.get(index)) {
                let (x, y, w, h) = part.rect;
                let from = map_svg_point_to_box((x, y), hits.viewbox, image);
                let to = map_svg_point_to_box((x + w, y + h), hits.viewbox, image);
                let shown = size((to.x - from.x).max(px(2.0)), (to.y - from.y).max(px(2.0)));
                let tint = p.accent.alpha(0.08);
                paint_box(Bounds::new(from, shown), 5.0, tint, 1.5, p.accent, window);
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

fn paint_box(at: Bounds<Pixels>, radius: f32, fill: Hsla, line: f32, color: Hsla, w: &mut Window) {
    w.paint_quad(quad(
        at,
        px(radius),
        fill,
        px(line),
        color,
        BorderStyle::Solid,
    ));
}

fn paint_subgraph_titles(
    hits: &DiagramHitIndex,
    image: Bounds<Pixels>,
    shown_scale: f32,
    p: SagePalette,
    window: &mut Window,
    cx: &mut App,
) {
    let font = Font {
        family: UI_FONT_FAMILY.into(),
        weight: FontWeight::SEMIBOLD,
        ..Font::default()
    };
    let shown = (image.size.width.into(), image.size.height.into());
    for badge in hits.visible_subgraph_lod_badges(shown_scale, shown) {
        let room = px((badge.width - PILL_PAD_X * 2.0).max(8.0));
        let text = window.text_system();
        let mut wrapper = text.line_wrapper(font.clone(), PILL_FONT);
        let label = badge.label.to_owned().into();
        let (label, _) = wrapper.truncate_line(label, room, "…", &[], TruncateFrom::End);
        let run = TextRun {
            len: label.len(),
            font: font.clone(),
            color: p.text_primary,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = text.shape_line(label, PILL_FONT, &[run], None);
        let width = f32::from(line.width) + PILL_PAD_X * 2.0;
        let width = width.min(badge.width).max(badge.width.min(20.0));
        let pill = Bounds::new(
            image.origin + point(px(badge.x), px(badge.y)),
            size(px(width), px(PILL_H)),
        );
        let fill = p.popover.alpha(0.92);
        paint_box(pill, 4.5, fill, 1.0, p.hairline_strong, window);
        let height = (line.ascent + line.descent).max(px(1.0));
        let at = pill.origin + point(px(PILL_PAD_X), (px(PILL_H) - height) * 0.5);
        _ = line.paint(at, height, TextAlign::Left, None, window, cx);
    }
}
