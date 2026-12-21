//! Pure-Rust spatial hit index (`DiagramHitIndex`) and subgraph-title LOD placement
//! extracted from post-tightened `mermaid_rs_renderer::Layout` for huge-diagram Fit UX
//! (`DIAGRAM-FIT-3`: hover-node crisp callout, single-click-to-focus 100%, subgraph LOD).

use mermaid_rs_renderer::layout::{DiagramData, Layout};

use super::normalize::DIAGRAM_NATURAL_FONT_PX;
use super::svg_safe::{find_svg_open_tag, parse_svg_dimensions, parse_viewbox_rect};

pub const MAX_HIT_BOXES: usize = 512;
pub const MAX_SUBGRAPH_LOD_BADGES: usize = 24;
pub const CALLOUT_MAX_FONT_CSS_PX: f32 = 9.5;
pub const SUBGRAPH_LOD_SCALE_THRESHOLD: f32 = 0.45;
pub const SUBGRAPH_LOD_MIN_SCREEN_W: f32 = 72.0;
pub const SUBGRAPH_LOD_MIN_SCREEN_H: f32 = 36.0;

const LOD: (f32, f32, f32, f32) = (18.0, 4.0, 2.0, 180.0);
type Rect = (f32, f32, f32, f32);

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
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedLodBadge {
    pub x: f32,
    pub y: f32,
    pub max_w: f32,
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
            HitBoxKind::Node | HitBoxKind::Note => 0u8,
            HitBoxKind::EdgeLabel => 1,
            HitBoxKind::Subgraph => 2,
        };
        self.boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| ux >= b.x && ux <= b.x + b.w && uy >= b.y && uy <= b.y + b.h)
            .min_by(|(ia, a), (ib, b)| {
                rank(a.kind)
                    .cmp(&rank(b.kind))
                    .then_with(|| (a.w * a.h).total_cmp(&(b.w * b.h)))
                    .then_with(|| ia.cmp(ib))
            })
    }

    /// Maps a hit box's SVG center through `viewbox` into `100%` intrinsic CSS coordinates.
    pub fn box_center_in_intrinsic(&self, hb: &DiagramHitBox, base_size: (f32, f32)) -> (f32, f32) {
        let ((vx, vy, vw, vh), (bw, bh)) =
            (self.viewbox, (base_size.0.max(1.0), base_size.1.max(1.0)));
        let (cx, cy) = (hb.x + hb.w * 0.5, hb.y + hb.h * 0.5);
        (
            (((cx - vx) / vw.max(1.0)) * bw).clamp(0.0, bw),
            (((cy - vy) / vh.max(1.0)) * bh).clamp(0.0, bh),
        )
    }

    /// Computes non-overlapping subgraph-title LOD pill placements inside `img_size` when
    /// `effective_scale < SUBGRAPH_LOD_SCALE_THRESHOLD (0.45)`, capped at `<= 24`.
    pub fn visible_subgraph_lod_badges(
        &self,
        effective_scale: f32,
        img_size: (f32, f32),
    ) -> Vec<PlacedLodBadge> {
        let ((iw, ih), (vx, vy, vw, vh)) = (img_size, self.viewbox);
        if !(effective_scale > 0.0 && effective_scale < SUBGRAPH_LOD_SCALE_THRESHOLD)
            || !(iw > 0.5 && ih > 0.5 && vw > 0.0 && vh > 0.0)
        {
            return Vec::new();
        }
        let mut ord: Vec<usize> = (0..self.subgraphs.len()).collect();
        ord.sort_by(|&a, &b| {
            let (sa, sb) = (&self.subgraphs[a], &self.subgraphs[b]);
            (sb.w * sb.h)
                .total_cmp(&(sa.w * sa.h))
                .then_with(|| a.cmp(&b))
        });
        let (lod_h, lod_pad, lod_gap, lod_max_w) = LOD;
        let (mut placed, mut out) = (Vec::<Rect>::new(), Vec::new());
        for idx in ord {
            if out.len() >= MAX_SUBGRAPH_LOD_BADGES {
                break;
            }
            let s = &self.subgraphs[idx];
            let (sx, sy) = (((s.x - vx) / vw) * iw, ((s.y - vy) / vh) * ih);
            let (sw, sh) = ((s.w / vw) * iw, (s.h / vh) * ih);
            if sw < SUBGRAPH_LOD_MIN_SCREEN_W || sh < SUBGRAPH_LOD_MIN_SCREEN_H {
                continue;
            }
            let max_w = (sw - lod_pad * 2.0).clamp(36.0, lod_max_w);
            let ew = (s.label.chars().count() as f32 * 6.4 + 14.0).clamp(32.0, max_w);
            let x = (sx + lod_pad).clamp(2.0, (iw - ew - 2.0).max(2.0));
            let y = (sy + lod_pad).clamp(2.0, (ih - lod_h - 2.0).max(2.0));
            let hit = placed.iter().any(|&(px, py, pw, ph)| {
                x < px + pw + lod_gap
                    && x + ew + lod_gap > px
                    && y < py + ph + lod_gap
                    && y + lod_h + lod_gap > py
            });
            if !hit {
                placed.push((x, y, ew, lod_h));
                let label = s.label.clone();
                out.push(PlacedLodBadge { x, y, max_w, label });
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
    mouse_xy: (f32, f32),
    img_origin: (f32, f32),
    img_size: (f32, f32),
    viewbox: Rect,
) -> Option<(f32, f32)> {
    let ((mx, my), (ox, oy), (iw, ih), (vx, vy, vw, vh)) =
        (mouse_xy, img_origin, img_size, viewbox);
    let fin = [mx, my, ox, oy, iw, ih, vx, vy, vw, vh]
        .into_iter()
        .all(f32::is_finite);
    if !fin || !(iw > 0.5 && ih > 0.5 && vw > 0.0 && vh > 0.0) {
        return None;
    }
    let (rx, ry) = (mx - ox, my - oy);
    (rx >= 0.0 && ry >= 0.0 && rx <= iw && ry <= ih)
        .then_some((vx + (rx / iw) * vw, vy + (ry / ih) * vh))
}

pub(super) fn build_hit_index_for_svg(layout: &Layout, svg: &str) -> Option<DiagramHitIndex> {
    let (iw, ih) = parse_svg_dimensions(svg);
    let vb = find_svg_open_tag(svg)
        .and_then(|(s, e)| parse_viewbox_rect(&svg[s..=e]))
        .unwrap_or((0.0, 0.0, iw, ih));
    build_hit_index(layout, vb)
}

fn cs(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cl(ls: &[String]) -> String {
    ls.iter()
        .map(|s| cs(s))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn lor(ls: &[String], fb: &str) -> String {
    let l = cl(ls);
    if l.is_empty() { cs(fb) } else { l }
}

fn ok_r((x, y, w, h): Rect) -> bool {
    [x, y, w, h].into_iter().all(f32::is_finite) && w > 0.5 && h > 0.5
}

fn enclosing(subs: &[DiagramSubgraphBadge], cx: f32, cy: f32, min_a: f32) -> Option<String> {
    subs.iter()
        .filter(|c| {
            cx >= c.x && cx <= c.x + c.w && cy >= c.y && cy <= c.y + c.h && c.w * c.h > min_a
        })
        .min_by(|a, b| (a.w * a.h).total_cmp(&(b.w * b.h)))
        .map(|c| c.label.clone())
}

fn collect_subgraphs(layout: &Layout) -> Vec<DiagramSubgraphBadge> {
    let mut subs = Vec::new();
    let mut add = |r: Rect, raw: String| {
        let label = raw.lines().next().map(cs).unwrap_or_default();
        if ok_r(r) && !label.is_empty() && subs.len() < MAX_HIT_BOXES {
            let (x, y, w, h) = r;
            subs.push(DiagramSubgraphBadge { x, y, w, h, label });
        }
    };
    for s in &layout.subgraphs {
        let r = (s.x, s.y, s.width, s.height);
        add(r, lor(&s.label_block.lines, &s.label));
    }
    match &layout.diagram {
        DiagramData::Sequence(seq) => {
            for b in &seq.boxes {
                if let Some(l) = &b.label {
                    add((b.x, b.y, b.width, b.height), cl(&l.lines));
                }
            }
            for f in &seq.frames {
                add((f.x, f.y, f.width, f.height), cl(&f.label.text.lines));
            }
        }
        DiagramData::C4(c4) => c4.boundaries.iter().for_each(|b| {
            add(
                (b.x, b.y, b.width, b.height),
                lor(&b.label.lines, &b.label.text),
            )
        }),
        DiagramData::Gantt(g) => {
            for s in &g.sections {
                add(
                    (g.chart_x, s.y, g.chart_width, s.height),
                    cl(&s.label.lines),
                );
            }
        }
        DiagramData::Timeline(tl) => {
            for s in &tl.sections {
                add((s.x, s.y, s.width, s.height), cl(&s.label.lines));
            }
        }
        DiagramData::Journey(j) => {
            for s in &j.sections {
                add((s.x, s.y, s.width, s.height), cl(&s.label.lines));
            }
        }
        _ => {}
    }
    subs
}

/// Builds a bounded `DiagramHitIndex` (`<= 512` hit boxes) from a post-tightened
/// `mermaid_rs_renderer::Layout` and exact root SVG `viewBox`. Returns `None` if empty.
pub fn build_hit_index(layout: &Layout, viewbox: Rect) -> Option<DiagramHitIndex> {
    use HitBoxKind::{EdgeLabel, Node, Note, Subgraph};
    if !(viewbox.2.is_finite() && viewbox.3.is_finite() && viewbox.2 > 0.0 && viewbox.3 > 0.0) {
        return None;
    }
    let subs = collect_subgraphs(layout);
    let mut boxes = Vec::new();
    let mut put = |r: Rect, title: String, parent_subgraph: Option<String>, kind: HitBoxKind| {
        if boxes.len() < MAX_HIT_BOXES && ok_r(r) && !title.is_empty() {
            boxes.push(DiagramHitBox {
                x: r.0,
                y: r.1,
                w: r.2,
                h: r.3,
                title,
                parent_subgraph,
                kind,
            });
        }
    };
    for (id, n) in layout.nodes.iter().filter(|(_, n)| !n.hidden) {
        let r = (n.x, n.y, n.width, n.height);
        let p = layout
            .subgraphs
            .iter()
            .enumerate()
            .filter(|(_, s)| s.nodes.iter().any(|nid| nid == id))
            .filter_map(|(si, s)| {
                let raw = lor(&s.label_block.lines, &s.label);
                let l = raw.lines().next().map(cs).unwrap_or_default();
                let key = (
                    s.nodes.len(),
                    (s.width * s.height).max(0.0).to_bits(),
                    usize::MAX - si,
                );
                (!l.is_empty()).then_some((key, l))
            })
            .min_by_key(|&(k, _)| k)
            .map(|(_, l)| l)
            .or_else(|| enclosing(&subs, r.0 + r.2 * 0.5, r.1 + r.3 * 0.5, 0.0));
        put(r, cl(&n.label.lines), p, Node);
    }
    let mut auto = |r: Rect, title: String, k: HitBoxKind| {
        let p = enclosing(&subs, r.0 + r.2 * 0.5, r.1 + r.3 * 0.5, 0.0);
        put(r, title, p, k);
    };
    match &layout.diagram {
        DiagramData::Graph { state_notes } => {
            for n in state_notes {
                auto((n.x, n.y, n.width, n.height), cl(&n.label.lines), Note);
            }
        }
        DiagramData::Sequence(seq) => {
            for f in seq.footboxes.iter().filter(|n| !n.hidden) {
                auto((f.x, f.y, f.width, f.height), cl(&f.label.lines), Node);
            }
            for n in &seq.notes {
                auto((n.x, n.y, n.width, n.height), cl(&n.label.lines), Note);
            }
        }
        DiagramData::C4(c4) => {
            for s in &c4.shapes {
                let mut pts = vec![lor(&s.label.lines, &s.label.text)];
                pts.extend(s.type_or_techn.as_ref().map(|t| cs(&t.text)));
                pts.extend(s.descr.as_ref().map(|d| cl(&d.lines)));
                pts.retain(|v| !v.is_empty());
                auto((s.x, s.y, s.width, s.height), pts.join("\n"), Node);
            }
            for r in &c4.rels {
                let mid = r.waypoints.get(r.waypoints.len() / 2).copied();
                let m = mid.unwrap_or(((r.start.0 + r.end.0) * 0.5, (r.start.1 + r.end.1) * 0.5));
                let (w, h) = (r.label.width.max(36.0), r.label.height.max(18.0));
                let rect = (m.0 + r.offset_x - w * 0.5, m.1 + r.offset_y - h * 0.5, w, h);
                auto(rect, cs(&r.label.text), EdgeLabel);
            }
        }
        DiagramData::Gantt(g) => {
            for t in &g.tasks {
                auto((t.x, t.y, t.width, t.height), cl(&t.label.lines), Node);
            }
        }
        DiagramData::Timeline(tl) => {
            for ev in &tl.events {
                let mut pts = vec![cl(&ev.time.lines)];
                pts.extend(ev.events.iter().map(|e| cl(&e.lines)));
                pts.retain(|v| !v.is_empty());
                auto((ev.x, ev.y, ev.width, ev.height), pts.join("\n"), Node);
            }
        }
        DiagramData::Journey(j) => {
            for t in &j.tasks {
                auto((t.x, t.y, t.width, t.height), cl(&t.label.lines), Node);
            }
        }
        DiagramData::Sankey(sk) => {
            for n in &sk.nodes {
                auto((n.x, n.y, n.width, n.height), cs(&n.label), Node);
            }
        }
        DiagramData::Quadrant(q) => {
            for pt in &q.points {
                let (w, h) = (pt.label.width.max(24.0), pt.label.height.max(18.0));
                auto(
                    (pt.x - w * 0.5, pt.y - h * 0.5, w, h),
                    cl(&pt.label.lines),
                    Node,
                );
            }
        }
        DiagramData::GitGraph(gg) => {
            for br in &gg.branches {
                let l = &br.label;
                auto(
                    (l.bg_x, l.bg_y, l.bg_width, l.bg_height),
                    cs(&br.name),
                    Node,
                );
            }
            for cm in &gg.commits {
                let t = cm
                    .label
                    .as_ref()
                    .map(|l| cs(&l.text))
                    .filter(|s| !s.is_empty());
                auto(
                    (cm.x - 10.0, cm.y - 10.0, 20.0, 20.0),
                    t.unwrap_or_else(|| cs(&cm.id)),
                    Node,
                );
            }
        }
        _ => {}
    }
    for e in &layout.edges {
        for (lbl, anc) in [
            (&e.label, e.label_anchor),
            (&e.start_label, e.start_label_anchor),
            (&e.end_label, e.end_label_anchor),
        ] {
            if let (Some(tb), Some((ax, ay))) = (lbl, anc) {
                let (w, h) = ((tb.width + 12.0).max(20.0), (tb.height + 8.0).max(16.0));
                auto((ax - w * 0.5, ay - h * 0.5, w, h), cl(&tb.lines), EdgeLabel);
            }
        }
    }
    for s in &subs {
        let p = enclosing(&subs, s.x + s.w * 0.5, s.y + s.h * 0.5, s.w * s.h + 1.0);
        put((s.x, s.y, s.w, s.h), s.label.clone(), p, Subgraph);
    }
    (!boxes.is_empty() || !subs.is_empty()).then_some(DiagramHitIndex {
        viewbox,
        boxes,
        subgraphs: subs,
    })
}
