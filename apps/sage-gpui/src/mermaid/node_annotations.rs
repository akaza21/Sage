//! `DiagramHitIndex`-backed node-level annotations (Blue pins + Annotate mode toggle) for
//! right-pane Mermaid/SVG diagrams.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, BorderStyle, Bounds, Font, FontWeight, InteractiveElement as _,
    IntoElement as _, MouseButton, ParentElement as _, Pixels, Point, SharedString,
    StatefulInteractiveElement as _, Styled as _, TextAlign, TextRun, Window, div, point,
    prelude::FluentBuilder as _, px, quad, size,
};
use gpui_component::h_flex;
use gpui_kit_assets::IconName as AssetIcon;

use super::hit_index::DiagramHitIndex;
use super::normalize::STAGE_PAD_PX;
use super::text_overlay::map_svg_point_to_box;
use super::zoom_pan::{ZOOM_STEP, ZoomPanState};
use crate::popover::{BoundsCell, bounds_tracker};
use crate::theme::{SagePalette, UI_FONT_FAMILY, ui_px};
use crate::ui::{Labeled as _, tinted_icon};

#[derive(Clone, Copy)]
pub(super) struct StageHover {
    pub index: usize,
    pub at: (f32, f32),
    pub quadrant: (bool, bool),
}

#[derive(Default, Clone, Copy)]
pub(super) struct StageRoom {
    pub content: (f32, f32),
    pub fallback: (f32, f32),
    pub min_height: f32,
    pub max_height: Option<f32>,
}

pub struct ZoomStageOptions {
    pub id: String,
    pub height: Option<f32>,
    pub max_height: Option<f32>,
    pub base_size: (f32, f32),
    pub default_viewport: (f32, f32),
    pub shown_scale: f32,
    pub hit_index: Option<Arc<DiagramHitIndex>>,
    pub backdrop: Option<AnyElement>,
}

#[derive(Debug, Clone)]
pub struct DiagramNodeAnnotate {
    pub node_id: String,
    pub label: String,
    pub position: Point<Pixels>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnotatedDiagramNode {
    pub id: String,
    pub node_id: String,
    pub comment: String,
}

pub type OnDiagramNodeAnnotate = Rc<dyn Fn(DiagramNodeAnnotate, &mut Window, &mut App)>;
pub type OnDiagramNodeFocus = Rc<dyn Fn(String, &mut Window, &mut App)>;
pub(super) type OnZoomStep = Rc<dyn Fn(fn(&mut ZoomPanState, f32), &mut App)>;

#[derive(Clone)]
pub struct DiagramNodeHooks {
    pub annotated: Arc<Vec<AnnotatedDiagramNode>>,
    pub on_annotate: OnDiagramNodeAnnotate,
    pub on_focus: OnDiagramNodeFocus,
}

impl std::fmt::Debug for DiagramNodeHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiagramNodeHooks")
            .field("annotated", &self.annotated.len())
            .finish()
    }
}

pub(super) fn paint_node_annotation_badges(
    hits: &DiagramHitIndex,
    annotated: &[AnnotatedDiagramNode],
    image: Bounds<Pixels>,
    p: SagePalette,
    window: &mut Window,
    cx: &mut App,
) {
    if annotated.is_empty() {
        return;
    }
    let font = Font {
        family: UI_FONT_FAMILY.into(),
        weight: FontWeight::BOLD,
        ..Font::default()
    };
    let mut drawn_nodes: Vec<&str> = Vec::new();
    for (idx, note) in annotated.iter().enumerate() {
        if drawn_nodes.contains(&note.node_id.as_str()) {
            continue;
        }
        let Some(part) = hits
            .boxes
            .iter()
            .find(|b| b.node_id == note.node_id || b.title == note.node_id)
        else {
            continue;
        };
        drawn_nodes.push(note.node_id.as_str());
        let (x, y, w, h) = part.rect;
        let from = map_svg_point_to_box((x, y), hits.viewbox, image);
        let to = map_svg_point_to_box((x + w, y + h), hits.viewbox, image);
        let outline = Bounds::new(
            from,
            size((to.x - from.x).max(px(4.0)), (to.y - from.y).max(px(4.0))),
        );
        window.paint_quad(quad(
            outline,
            px(5.0),
            p.accent.alpha(0.08),
            px(1.5),
            p.accent,
            BorderStyle::Solid,
        ));
        let badge_sz = px(16.0);
        let pin = Bounds::new(
            point(
                (to.x - badge_sz * 0.6).max(image.origin.x),
                (from.y - badge_sz * 0.4).max(image.origin.y),
            ),
            size(badge_sz, badge_sz),
        );
        window.paint_quad(quad(
            pin,
            px(8.0),
            p.accent,
            px(1.0),
            p.window,
            BorderStyle::Solid,
        ));
        let label: SharedString = (idx + 1).to_string().into();
        let run = TextRun {
            len: label.len(),
            font: font.clone(),
            color: gpui::white(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window
            .text_system()
            .shape_line(label, px(9.5), &[run], None);
        let text_h = (shaped.ascent + shaped.descent).max(px(1.0));
        let at = pin.origin + point((badge_sz - shaped.width) * 0.5, (badge_sz - text_h) * 0.5);
        _ = shaped.paint(at, text_h, TextAlign::Left, None, window, cx);
    }
}

pub(super) fn dispatch_node_click(
    hooks: &DiagramNodeHooks,
    node_id: String,
    label: String,
    position: Point<Pixels>,
    annotate_mode: bool,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    if annotate_mode {
        (hooks.on_annotate)(
            DiagramNodeAnnotate {
                node_id,
                label,
                position,
            },
            window,
            cx,
        );
        return true;
    }
    if let Some(existing) = hooks
        .annotated
        .iter()
        .find(|n| n.node_id == node_id || n.node_id == label)
    {
        (hooks.on_focus)(existing.id.clone(), window, cx);
        return true;
    }
    false
}

pub(super) fn render_annotate_toggle_button(
    id: &str,
    active: bool,
    p: SagePalette,
    on_toggle: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let toggle_id = format!("{id}-annotate");
    let (bg, fg, border) = if active {
        (p.accent_surface, p.accent_text, p.accent)
    } else {
        (
            gpui::transparent_black(),
            p.text_muted,
            gpui::transparent_black(),
        )
    };
    h_flex()
        .id(SharedString::from(toggle_id.clone()))
        .debug_selector(move || toggle_id)
        .h(px(22.0))
        .px(px(6.0))
        .gap(px(4.0))
        .rounded(px(5.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .cursor_pointer()
        .text_size(ui_px(11.0))
        .text_color(fg)
        .labeled("Annotate diagram nodes")
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| on_toggle(window, cx))
        .child(tinted_icon(AssetIcon::MessageSquare, 11.5, fg))
        .child("Annotate")
}

pub(super) fn render_stage_zoom_controls_view(
    id: &str,
    view: ZoomPanState,
    shown_scale: f32,
    p: SagePalette,
    on_step: OnZoomStep,
) -> AnyElement {
    let percent = (view.scale(shown_scale) * 100.0).round().clamp(1.0, 400.0);
    let is_natural = !view.fit_mode && percent == 100.0;
    let pill = |name, label: SharedString, active, change: fn(&mut ZoomPanState, f32)| {
        let id = format!("{id}-{name}");
        let on_step = Rc::clone(&on_step);
        h_flex()
            .id(SharedString::from(id.clone()))
            .debug_selector(|| id)
            .h(px(22.0))
            .min_w(px(24.0))
            .px(px(6.0))
            .justify_center()
            .rounded(px(5.0))
            .cursor_pointer()
            .text_size(ui_px(11.0))
            .text_color(p.text_secondary)
            .map(|pill| {
                if active {
                    pill.bg(p.row_selected)
                        .text_color(p.text_primary)
                        .font_weight(FontWeight::MEDIUM)
                } else {
                    pill.hover(|pill| pill.bg(p.row_hover))
                }
            })
            .on_click(move |_, _, cx| on_step(change, cx))
            .child(label)
    };
    h_flex()
        .debug_selector(|| format!("{id}-zcontrols"))
        .p(px(2.0))
        .gap(px(2.0))
        .rounded(px(7.0))
        .bg(p.popover)
        .border_1()
        .border_color(p.hairline_strong)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(pill("zout", "−".into(), false, |view, scale| {
            view.zoom_to(view.scale(scale) - ZOOM_STEP);
        }))
        .child(pill(
            "zpct",
            format!("{percent}%").into(),
            is_natural,
            |view, _| *view = ZoomPanState::natural_100(),
        ))
        .child(pill("zin", "+".into(), false, |view, scale| {
            view.zoom_to(view.scale(scale) + ZOOM_STEP);
        }))
        .child(pill("zfit", "Fit".into(), view.fit_mode, |view, _| {
            *view = ZoomPanState::default();
        }))
        .into_any_element()
}

pub(super) fn render_stage_viewport_body(
    view: ZoomPanState,
    content: AnyElement,
    image_bounds: BoundsCell,
    overlay: Option<AnyElement>,
) -> AnyElement {
    div()
        .relative()
        .map(|area| {
            if view.fit_mode {
                area.size_full()
                    .p(px(STAGE_PAD_PX))
                    .flex()
                    .items_center()
                    .justify_center()
            } else {
                area.flex_shrink_0()
                    .left(px(view.pan_x))
                    .top(px(view.pan_y))
            }
        })
        .child(match overlay {
            Some(overlay) => div()
                .relative()
                .flex_shrink_0()
                .child(content)
                .child(bounds_tracker(image_bounds))
                .child(overlay)
                .into_any_element(),
            None => content,
        })
        .into_any_element()
}
