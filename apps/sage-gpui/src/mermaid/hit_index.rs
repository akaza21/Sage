//! Pure-Rust spatial hit index (`DiagramHitIndex`) and subgraph-title LOD placement
//! extracted from post-tightened `mermaid_rs_renderer::Layout` for huge-diagram Fit UX
//! (`DIAGRAM-FIT-3`: hover-node crisp callout, single-click-to-focus 100%, subgraph LOD).

use std::sync::Arc;

use mermaid_rs_renderer::layout::Layout;

use super::hit_index_extract::{
    KIND_EDGE, KIND_NOTE, Rect, cl, collect_subgraphs, cs, lor, ok_r, push_diagram_boxes,
};
use super::normalize::DIAGRAM_NATURAL_FONT_PX;
use super::svg_safe::{find_svg_open_tag, parse_svg_dimensions, parse_viewbox_rect};

pub const MAX_HIT_BOXES: usize = 512;
pub const MAX_SUBGRAPH_LOD_BADGES: usize = 24;
pub const CALLOUT_MAX_FONT_CSS_PX: f32 = 9.5;
pub const SUBGRAPH_LOD_SCALE_THRESHOLD: f32 = 0.45;
pub const SUBGRAPH_LOD_MIN_SCREEN_W: f32 = 72.0;
pub const SUBGRAPH_LOD_MIN_SCREEN_H: f32 = 36.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitBoxKind {
    Node,
    Note,
    EdgeLabel,
    Subgraph,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiagramHitBox {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub title: String,
    pub parent_subgraph: Option<String>,
    pub kind: HitBoxKind,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiagramSubgraphBadge {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub label: String,
}

/// Screen-space placement for one non-overlapping subgraph-title LOD pill inside the image box.
/// `width` is the exact reserved pill width; painting must never exceed `width`.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedLodBadge {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiagramHitIndex {
    pub viewbox: Rect,
    pub boxes: Vec<DiagramHitBox>,
    pub subgraphs: Vec<DiagramSubgraphBadge>,
}

impl DiagramHitIndex {
    /// Estimated heap footprint for `ParsedSvgEntry` and `CachedDiagram` cache budget accounting.
    pub fn estimated_bytes(&self) -> usize {
        let strs: usize = self
            .boxes
            .iter()
            .map(|b| b.title.len() + b.parent_subgraph.as_ref().map_or(0, String::len))
            .chain(self.subgraphs.iter().map(|s| s.label.len()))
            .sum();
        std::mem::size_of::<Self>()
            + self.boxes.capacity() * std::mem::size_of::<DiagramHitBox>()
            + self.subgraphs.capacity() * std::mem::size_of::<DiagramSubgraphBadge>()
            + strs
    }

    /// Deterministic hit-test in SVG user-space: `Node`/`Note` > `EdgeLabel` > `Subgraph` (smallest area first).
    pub fn hit_test(&self, ux: f32, uy: f32) -> Option<(usize, &DiagramHitBox)> {
        if !ux.is_finite() || !uy.is_finite() {
            return None;
        }
        let rank = |k| match k {
            HitBoxKind::Subgraph => 2u8,
            HitBoxKind::EdgeLabel => 1,
            _ => 0,
        };
        self.boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| ux >= b.x && ux <= b.x + b.w && uy >= b.y && uy <= b.y + b.h)
            .min_by_key(|&(i, b)| (rank(b.kind), (b.w * b.h).max(0.0).to_bits(), i))
    }

    /// Maps an SVG user-space point `(ux, uy)` through `viewbox` into `100%` intrinsic CSS coords.
    pub fn svg_point_to_intrinsic(&self, ux: f32, uy: f32, (bw, bh): (f32, f32)) -> (f32, f32) {
        let ((vx, vy, vw, vh), (bw, bh)) = (self.viewbox, (bw.max(1.0), bh.max(1.0)));
        (
            (((ux - vx) / vw.max(1.0)) * bw).clamp(0.0, bw),
            (((uy - vy) / vh.max(1.0)) * bh).clamp(0.0, bh),
        )
    }

    /// Maps a hit box's SVG center through `viewbox` into `100%` intrinsic CSS coordinates.
    pub fn box_center_in_intrinsic(&self, hb: &DiagramHitBox, base_size: (f32, f32)) -> (f32, f32) {
        self.svg_point_to_intrinsic(hb.x + hb.w * 0.5, hb.y + hb.h * 0.5, base_size)
    }

    /// Computes non-overlapping subgraph-title LOD pill placements inside `img_size` when
    /// `effective_scale < SUBGRAPH_LOD_SCALE_THRESHOLD (0.45)`, capped at `<= 24`.
    pub fn visible_subgraph_lod_badges(
        &self,
        effective_scale: f32,
        (iw, ih): (f32, f32),
    ) -> Vec<PlacedLodBadge> {
        let (vx, vy, vw, vh) = self.viewbox;
        if !(effective_scale > 0.0 && effective_scale < SUBGRAPH_LOD_SCALE_THRESHOLD)
            || !(iw > 0.5 && ih > 0.5 && vw > 0.0 && vh > 0.0)
        {
            return Vec::new();
        }
        let mut ord: Vec<&DiagramSubgraphBadge> = self.subgraphs.iter().collect();
        ord.sort_by(|a, b| (b.w * b.h).total_cmp(&(a.w * a.h)));
        let mut out: Vec<PlacedLodBadge> = Vec::new();
        for s in ord {
            if out.len() >= MAX_SUBGRAPH_LOD_BADGES {
                break;
            }
            let (sw, sh) = ((s.w / vw) * iw, (s.h / vh) * ih);
            if sw < SUBGRAPH_LOD_MIN_SCREEN_W || sh < SUBGRAPH_LOD_MIN_SCREEN_H {
                continue;
            }
            let max_w = (sw - 8.0).clamp(36.0, 180.0).min((iw - 4.0).max(20.0));
            let width = (est_lod_label_px(&s.label) + 14.0).clamp(32.0, max_w);
            let x = (((s.x - vx) / vw) * iw + 4.0).clamp(2.0, (iw - width - 2.0).max(2.0));
            let y = (((s.y - vy) / vh) * ih + 4.0).clamp(2.0, (ih - 20.0).max(2.0));
            let hit = out.iter().any(|b| {
                x < b.x + b.width + 2.0 && x + width + 2.0 > b.x && y < b.y + 20.0 && y + 20.0 > b.y
            });
            if !hit {
                out.push(PlacedLodBadge {
                    x,
                    y,
                    width,
                    label: s.label.clone(),
                });
            }
        }
        out
    }
}

/// Returns `true` when zoomed-out Fit/Viewport text falls below `CALLOUT_MAX_FONT_CSS_PX (9.5 px)`.
pub fn should_show_hover_callout(effective_scale: f32) -> bool {
    effective_scale > 0.0 && (effective_scale * DIAGRAM_NATURAL_FONT_PX) < CALLOUT_MAX_FONT_CSS_PX
}

/// Maps window pointer coordinates into SVG user-space coordinates via painted image bounds and
/// root `viewBox` (including negative viewBox origins). Returns `None` outside the image box.
pub fn pointer_to_svg_point(
    (mx, my): (f32, f32),
    (ox, oy): (f32, f32),
    (iw, ih): (f32, f32),
    (vx, vy, vw, vh): Rect,
) -> Option<(f32, f32)> {
    let ok = [mx, my, ox, oy, iw, ih, vx, vy, vw, vh]
        .into_iter()
        .all(f32::is_finite);
    if !ok || !(iw > 0.5 && ih > 0.5 && vw > 0.0 && vh > 0.0) {
        return None;
    }
    let (rx, ry) = (mx - ox, my - oy);
    (rx >= 0.0 && ry >= 0.0 && rx <= iw && ry <= ih)
        .then_some((vx + (rx / iw) * vw, vy + (ry / ih) * vh))
}

pub(super) fn build_hit_index_for_svg(layout: &Layout, svg: &str) -> Option<Arc<DiagramHitIndex>> {
    let (iw, ih) = parse_svg_dimensions(svg);
    let vb = find_svg_open_tag(svg)
        .and_then(|(s, e)| parse_viewbox_rect(&svg[s..=e]))
        .unwrap_or((0.0, 0.0, iw, ih));
    build_hit_index(layout, vb).map(Arc::new)
}

fn est_lod_label_px(s: &str) -> f32 {
    s.chars()
        .map(|c| {
            if c >= '\u{1100}' {
                11.0
            } else if "WMQGO@".contains(c) {
                8.8
            } else {
                6.6
            }
        })
        .sum()
}

fn enclosing(subs: &[DiagramSubgraphBadge], cx: f32, cy: f32, min_a: f32) -> Option<String> {
    subs.iter()
        .filter(|c| {
            cx >= c.x && cx <= c.x + c.w && cy >= c.y && cy <= c.y + c.h && c.w * c.h > min_a
        })
        .min_by(|a, b| (a.w * a.h).total_cmp(&(b.w * b.h)))
        .map(|c| c.label.clone())
}

/// Builds a bounded `DiagramHitIndex` (`<= 512` hit boxes, `<= 24` LOD subgraphs) from a
/// post-tightened `mermaid_rs_renderer::Layout` and exact root SVG `viewBox`.
pub fn build_hit_index(layout: &Layout, viewbox: Rect) -> Option<DiagramHitIndex> {
    use HitBoxKind::{EdgeLabel, Node, Subgraph};
    if !(viewbox.2.is_finite() && viewbox.3.is_finite() && viewbox.2 > 0.0 && viewbox.3 > 0.0) {
        return None;
    }
    let all_subs: Vec<DiagramSubgraphBadge> = collect_subgraphs(layout, MAX_HIT_BOXES)
        .into_iter()
        .map(|((x, y, w, h), label)| DiagramSubgraphBadge { x, y, w, h, label })
        .collect();
    let mut subgraphs = all_subs.clone();
    subgraphs.sort_by(|a, b| (b.w * b.h).total_cmp(&(a.w * a.h)));
    subgraphs.truncate(MAX_SUBGRAPH_LOD_BADGES);
    let cap = MAX_HIT_BOXES.saturating_sub(subgraphs.len());
    let mut boxes = Vec::new();
    let put = |out: &mut Vec<DiagramHitBox>,
               (x, y, w, h): Rect,
               title: String,
               p: Option<String>,
               kind,
               lim| {
        if out.len() < lim && ok_r((x, y, w, h)) && !title.is_empty() {
            let min_a = if kind == Subgraph { w * h + 1.0 } else { 0.0 };
            let parent_subgraph =
                p.or_else(|| enclosing(&all_subs, x + w * 0.5, y + h * 0.5, min_a));
            out.push(DiagramHitBox {
                x,
                y,
                w,
                h,
                title,
                parent_subgraph,
                kind,
            });
        }
    };
    for (id, n) in layout.nodes.iter().filter(|(_, n)| !n.hidden) {
        if boxes.len() >= cap {
            break;
        }
        let p = layout
            .subgraphs
            .iter()
            .enumerate()
            .filter(|(_, s)| s.nodes.contains(id))
            .filter_map(|(si, s)| {
                let l = lor(&s.label_block.lines, &s.label).lines().next().map(cs)?;
                let a = (s.width * s.height).max(0.0).to_bits();
                (!l.is_empty()).then_some(((s.nodes.len(), a, usize::MAX - si), l))
            })
            .min_by_key(|&(k, _)| k)
            .map(|(_, l)| l);
        put(
            &mut boxes,
            (n.x, n.y, n.width, n.height),
            cl(&n.label.lines),
            p,
            Node,
            cap,
        );
    }
    push_diagram_boxes(&layout.diagram, &mut |r, t, tag| {
        let k = match tag {
            KIND_NOTE => HitBoxKind::Note,
            KIND_EDGE => EdgeLabel,
            _ => Node,
        };
        put(&mut boxes, r, t, None, k, cap);
    });
    for e in &layout.edges {
        if boxes.len() >= cap {
            break;
        }
        for (lbl, anc) in [
            (&e.label, e.label_anchor),
            (&e.start_label, e.start_label_anchor),
            (&e.end_label, e.end_label_anchor),
        ] {
            if let (Some(tb), Some((ax, ay))) = (lbl, anc) {
                let (w, h) = ((tb.width + 12.0).max(20.0), (tb.height + 8.0).max(16.0));
                put(
                    &mut boxes,
                    (ax - w * 0.5, ay - h * 0.5, w, h),
                    cl(&tb.lines),
                    None,
                    EdgeLabel,
                    cap,
                );
            }
        }
    }
    for s in &subgraphs {
        put(
            &mut boxes,
            (s.x, s.y, s.w, s.h),
            s.label.clone(),
            None,
            Subgraph,
            MAX_HIT_BOXES,
        );
    }
    (!boxes.is_empty() || !subgraphs.is_empty()).then_some(DiagramHitIndex {
        viewbox,
        boxes,
        subgraphs,
    })
}
