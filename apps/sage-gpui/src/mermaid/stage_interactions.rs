//! Interactive stage hover/click state, hover-node highlight & subgraph-title LOD canvas painter,
//! and bounded native-text hover callout card for zoomed-out huge diagrams (`DIAGRAM-FIT-3`).

use std::sync::Arc;

use gpui::{
    AnyElement, BorderStyle, Bounds, Edges, Font, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, SharedString, Styled as _, TextAlign, TextRun, canvas,
    div, point, prelude::FluentBuilder as _, px, quad, size,
};
use gpui_component::v_flex;

use super::hit_index::{
    DiagramHitBox, DiagramHitIndex, HitBoxKind, SUBGRAPH_LOD_SCALE_THRESHOLD, pointer_to_svg_point,
    should_show_hover_callout,
};
pub use super::stage_callout::{
    CALLOUT_CURSOR_GAP_PX, CALLOUT_MARGIN_PX, CALLOUT_MAX_HEIGHT_PX, CALLOUT_MAX_WIDTH_PX,
    compute_callout_rect, layout_callout_card,
};
use super::text_overlay::map_svg_point_to_box;
use crate::popover::BoundsCell;
use crate::theme::{SagePalette, UI_FONT_FAMILY};

const LOD_PILL_H: f32 = 18.0;
const LOD_PAD_X: f32 = 6.0;
const LOD_FONT_PX: f32 = 10.5;

/// Per-stage hover, callout quadrant, image bounds, content generation, and click-focus state.
/// Drag hysteresis (`DRAG_THRESHOLD_PX`) lives solely in `ZoomPanState`.
#[derive(Default)]
pub struct StageInteractionState {
    pub image_bounds: BoundsCell,
    pub hovered_idx: Option<usize>,
    pub hover_stage_pos: Option<(f32, f32)>,
    pub hover_quadrant: Option<(bool, bool)>,
    pub just_focused_from_fit: bool,
    pub content_key: u64,
}

fn bounds_rect(b: Bounds<Pixels>) -> ((f32, f32), (f32, f32)) {
    let (ox, oy) = (f32::from(b.origin.x), f32::from(b.origin.y));
    (
        (ox, oy),
        (f32::from(b.size.width), f32::from(b.size.height)),
    )
}

impl StageInteractionState {
    pub fn clear_hover(&mut self) -> bool {
        let had = self.hovered_idx.take().is_some();
        (self.hover_stage_pos, self.hover_quadrant) = (None, None);
        had
    }

    pub fn sync_content_key(&mut self, key: u64) {
        if self.content_key != key {
            self.content_key = key;
            self.just_focused_from_fit = false;
            self.clear_hover();
        }
    }

    /// Updates hovered hit-box index and callout anchor. Returns `true` ONLY when `hovered_idx`
    /// or callout quadrant changes so idle cursor motion never spams `cx.notify()`.
    pub fn update_hover(
        &mut self,
        hit_index: Option<&DiagramHitIndex>,
        effective_scale: f32,
        window_pos: (f32, f32),
        stage_bounds: Option<Bounds<Pixels>>,
    ) -> bool {
        let (Some(hi), Some(ib)) = (hit_index, self.image_bounds.get()) else {
            return self.clear_hover();
        };
        if !should_show_hover_callout(effective_scale) {
            return self.clear_hover();
        }
        let (img_o, img_s) = bounds_rect(ib);
        let Some((ux, uy)) = pointer_to_svg_point(window_pos, img_o, img_s, hi.viewbox) else {
            return self.clear_hover();
        };
        let Some((idx, _)) = hi.hit_test(ux, uy) else {
            return self.clear_hover();
        };
        let (so, ss) = stage_bounds.map(bounds_rect).unwrap_or((img_o, img_s));
        let sp = (window_pos.0 - so.0, window_pos.1 - so.1);
        let quad = (sp.0 > ss.0.max(1.0) * 0.5, sp.1 > ss.1.max(1.0) * 0.5);
        if self.hovered_idx == Some(idx) && self.hover_quadrant == Some(quad) {
            return false;
        }
        (self.hovered_idx, self.hover_stage_pos, self.hover_quadrant) =
            (Some(idx), Some(sp), Some(quad));
        true
    }
}

/// Resolves the `100%` intrinsic focus target under `window_pos`: box center for `Node`/`Note`/
/// `EdgeLabel`, and exact clicked SVG point `(ux, uy)` for `Subgraph` empty-space clicks.
pub fn hit_intrinsic_center_at(
    hit_index: &DiagramHitIndex,
    image_bounds: Option<Bounds<Pixels>>,
    window_pos: (f32, f32),
    base_size: (f32, f32),
) -> Option<(f32, f32)> {
    let (origin, sz) = bounds_rect(image_bounds?);
    let (ux, uy) = pointer_to_svg_point(window_pos, origin, sz, hit_index.viewbox)?;
    let (_, hb) = hit_index.hit_test(ux, uy)?;
    Some(match hb.kind {
        HitBoxKind::Subgraph => hit_index.svg_point_to_intrinsic(ux, uy, base_size),
        _ => hit_index.box_center_in_intrinsic(hb, base_size),
    })
}

fn shape_lod_line(
    text: &str,
    max_w: f32,
    font: Font,
    color: Hsla,
    w: &mut gpui::Window,
) -> gpui::ShapedLine {
    let shape = |s: String, win: &mut gpui::Window| {
        let shared = SharedString::from(s);
        let run = TextRun {
            len: shared.len(),
            font: font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        win.text_system()
            .shape_line(shared, px(LOD_FONT_PX), &[run], None)
    };
    let full = shape(text.to_owned(), w);
    if f32::from(full.width) <= max_w {
        return full;
    }
    let cs: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0usize, cs.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let cand: String = cs[..mid].iter().collect::<String>() + "…";
        if f32::from(shape(cand, w).width) <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    shape(cs[..lo].iter().collect::<String>() + "…", w)
}

fn paint_box(r: Bounds<Pixels>, rad: f32, bg: Hsla, bw: f32, b: Hsla, w: &mut gpui::Window) {
    w.paint_quad(quad(
        r,
        px(rad),
        bg,
        Edges::all(px(bw)),
        b,
        BorderStyle::Solid,
    ));
}

/// Paints hovered hit-box accent highlight (`< 9.5 CSS px`) and crisp native `10.5 px` Semibold
/// subgraph-title LOD pill badges (`< 0.45`) strictly within each badge's reserved `width`.
pub fn render_hit_highlight_and_lod_overlay(
    hit_index: Arc<DiagramHitIndex>,
    hovered_idx: Option<usize>,
    effective_scale: f32,
    p: SagePalette,
) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let (bo, bs) = bounds_rect(bounds);
            if bs.0 <= 0.5
                || bs.1 <= 0.5
                || hit_index.viewbox.2 <= 0.0
                || hit_index.viewbox.3 <= 0.0
            {
                return;
            }
            if effective_scale < SUBGRAPH_LOD_SCALE_THRESHOLD {
                let font = Font {
                    family: SharedString::from(UI_FONT_FAMILY),
                    weight: FontWeight::SEMIBOLD,
                    ..Font::default()
                };
                let bg = Hsla {
                    a: 0.92,
                    ..p.popover
                };
                for b in hit_index.visible_subgraph_lod_badges(effective_scale, bs) {
                    let sh = shape_lod_line(
                        &b.label,
                        (b.width - LOD_PAD_X * 2.0).max(8.0),
                        font.clone(),
                        p.text_primary,
                        window,
                    );
                    let pw = (f32::from(sh.width) + LOD_PAD_X * 2.0)
                        .min(b.width)
                        .max(20.0_f32.min(b.width));
                    let (x0, y0) = (bo.0 + b.x, bo.1 + b.y);
                    let r = Bounds::new(point(px(x0), px(y0)), size(px(pw), px(LOD_PILL_H)));
                    paint_box(r, 4.5, bg, 1.0, p.hairline_strong, window);
                    let lh = (f32::from(sh.ascent) + f32::from(sh.descent)).max(1.0);
                    let pt = point(px(x0 + LOD_PAD_X), px(y0 + (LOD_PILL_H - lh) * 0.5));
                    let _ = sh.paint(pt, px(lh), TextAlign::Left, None, window, cx);
                }
            }
            if should_show_hover_callout(effective_scale)
                && let Some(hb) = hovered_idx.and_then(|i| hit_index.boxes.get(i))
            {
                let (x0, y0) = map_svg_point_to_box(hb.x, hb.y, hit_index.viewbox, bo, bs);
                let (x1, y1) =
                    map_svg_point_to_box(hb.x + hb.w, hb.y + hb.h, hit_index.viewbox, bo, bs);
                let sz = size(px((x1 - x0).max(2.0)), px((y1 - y0).max(2.0)));
                let r = Bounds::new(point(px(x0), px(y0)), sz);
                let tint = Hsla {
                    a: 0.08,
                    ..p.accent
                };
                paint_box(r, 5.0, tint, 1.5, p.accent, window);
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

/// Renders the non-interactive floating native GPUI callout card clamped inside `stage_size`
/// with hard `max_h` + `overflow_hidden` (zero pointer interception).
pub fn render_hover_callout_card(
    hb: &DiagramHitBox,
    stage_pos: (f32, f32),
    stage_size: (f32, f32),
    fit_mode: bool,
    p: SagePalette,
) -> AnyElement {
    let eb = hb
        .parent_subgraph
        .as_deref()
        .filter(|s| !s.is_empty() && *s != hb.title.as_str());
    let ((left, top, cw, ch), lines) = layout_callout_card(hb, stage_pos, stage_size, fit_mode);
    v_flex()
        .debug_selector(|| "diag-hover-callout".to_owned())
        .absolute()
        .left(px(left))
        .top(px(top))
        .w(px(cw))
        .max_w(px(cw))
        .max_h(px(ch))
        .overflow_hidden()
        .px(px(10.0))
        .py(px(7.0))
        .gap(px(3.0))
        .rounded(px(8.0))
        .bg(p.popover)
        .border_1()
        .border_color(p.hairline_strong)
        .shadow_md()
        .when_some(eb, |c, parent| {
            c.child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_muted)
                    .truncate()
                    .child(parent.to_owned()),
            )
        })
        .children(lines.into_iter().map(|line| {
            div()
                .text_size(px(12.5))
                .line_height(px(16.5))
                .text_color(p.text_primary)
                .truncate()
                .child(line)
        }))
        .when(fit_mode, |c| {
            c.child(
                div()
                    .debug_selector(|| "diag-hover-callout-hint".to_owned())
                    .text_size(px(10.0))
                    .text_color(p.text_muted)
                    .child("Click to focus 100%"),
            )
        })
        .into_any_element()
}

/// Wraps diagram content with exact painted `image_bounds` tracking plus hover-highlight /
/// subgraph LOD canvas overlay, and builds the optional floating callout card.
pub(super) fn wrap_stage_interactions(
    content: AnyElement,
    hit_index: Option<Arc<DiagramHitIndex>>,
    inter: &StageInteractionState,
    vp: super::zoom_pan::ZoomPanState,
    eff_scale: f32,
    stage_size: (f32, f32),
    p: SagePalette,
) -> (AnyElement, Option<AnyElement>, bool) {
    let hovered_box = (!vp.dragging && should_show_hover_callout(eff_scale))
        .then(|| {
            hit_index
                .as_deref()
                .and_then(|hi| inter.hovered_idx.and_then(|i| hi.boxes.get(i)))
        })
        .flatten();
    let can_focus = vp.fit_mode && hovered_box.is_some();
    let callout = hovered_box.and_then(|hb| {
        inter
            .hover_stage_pos
            .map(|pos| render_hover_callout_card(hb, pos, stage_size, vp.fit_mode, p))
    });
    let wrapped = if let Some(hi) = hit_index {
        div()
            .relative()
            .flex_shrink_0()
            .child(content)
            .child(crate::popover::bounds_tracker(inter.image_bounds.clone()))
            .child(render_hit_highlight_and_lod_overlay(
                hi,
                inter.hovered_idx,
                eff_scale,
                p,
            ))
            .into_any_element()
    } else {
        content
    };
    (wrapped, callout, can_focus)
}
