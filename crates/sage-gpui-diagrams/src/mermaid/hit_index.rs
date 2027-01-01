use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::Arc;

use gpui::{Bounds, Pixels, Point};
use mermaid_rs_renderer::layout::Layout;

pub use super::hit_index_extract::HitBoxKind;
use super::hit_index_extract::{
    collect_subgraphs, first_line, is_drawn, joined, push_diagram_boxes,
};
use super::normalize::DIAGRAM_NATURAL_FONT_PX;
use super::svg_safe::{Rect, find_svg_open_tag, parse_svg_dimensions, parse_viewbox_rect};
use super::text_extract::{around, edge_labels};

const MAX_HIT_BOXES: usize = 512;
const MAX_SUBGRAPH_LOD_BADGES: usize = 24;
const CALLOUT_MAX_FONT_CSS_PX: f32 = 9.5;
const SUBGRAPH_LOD_SCALE_THRESHOLD: f32 = 0.45;
const SUBGRAPH_LOD_MIN_SCREEN: (f32, f32) = (72.0, 36.0);

#[derive(Debug, Clone, PartialEq)]
pub struct DiagramHitBox {
    pub node_id: String,
    pub rect: Rect,
    pub title: String,
    pub parent_subgraph: Option<String>,
    pub kind: HitBoxKind,
}

pub(super) struct PlacedLodBadge<'a> {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub label: &'a str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiagramHitIndex {
    pub viewbox: Rect,
    pub boxes: Vec<DiagramHitBox>,
    pub subgraphs: Vec<(Rect, String)>,
}

fn area((_, _, w, h): Rect) -> f32 {
    w * h
}

fn contains((x, y, w, h): Rect, (at_x, at_y): (f32, f32)) -> bool {
    (x..=x + w).contains(&at_x) && (y..=y + h).contains(&at_y)
}

fn center((x, y, w, h): Rect) -> (f32, f32) {
    (x + w * 0.5, y + h * 0.5)
}

impl DiagramHitIndex {
    pub fn estimated_bytes(&self) -> usize {
        let parents = self.boxes.iter().flat_map(|part| &part.parent_subgraph);
        let ids = self.boxes.iter().map(|part| &part.node_id);
        let titles = self.boxes.iter().map(|part| &part.title);
        let labels = self.subgraphs.iter().map(|(_, label)| label);
        std::mem::size_of::<Self>()
            + self.boxes.capacity() * std::mem::size_of::<DiagramHitBox>()
            + self.subgraphs.capacity() * std::mem::size_of::<(Rect, String)>()
            + (titles.chain(ids).chain(parents).chain(labels))
                .map(String::len)
                .sum::<usize>()
    }

    pub(super) fn point_under(
        &self,
        pointer: Point<Pixels>,
        image: Bounds<Pixels>,
    ) -> Option<(f32, f32)> {
        let (x, y, w, h) = self.viewbox;
        image.contains(&pointer).then(|| {
            let at = pointer - image.origin;
            (
                x + at.x / image.size.width * w,
                y + at.y / image.size.height * h,
            )
        })
    }

    pub(super) fn hit_test(&self, at: (f32, f32)) -> Option<(usize, &DiagramHitBox)> {
        let rank = |kind| match kind {
            HitBoxKind::Node | HitBoxKind::Note => 0,
            HitBoxKind::EdgeLabel => 1,
            HitBoxKind::Subgraph => 2,
        };
        let under = self.boxes.iter().enumerate();
        under
            .filter(|(_, part)| contains(part.rect, at))
            .min_by_key(|&(index, part)| (rank(part.kind), area(part.rect).to_bits(), index))
    }

    pub(super) fn focus_point(&self, at: (f32, f32), base: (f32, f32)) -> Option<(f32, f32)> {
        let (_, part) = self.hit_test(at)?;
        let (x, y) = match part.kind {
            HitBoxKind::Subgraph => at,
            _ => center(part.rect),
        };
        let (left, top, w, h) = self.viewbox;
        Some((
            ((x - left) / w.max(1.0) * base.0).clamp(0.0, base.0),
            ((y - top) / h.max(1.0) * base.1).clamp(0.0, base.1),
        ))
    }

    pub(super) fn visible_subgraph_lod_badges(
        &self,
        shown_scale: f32,
        (image_w, image_h): (f32, f32),
    ) -> Vec<PlacedLodBadge<'_>> {
        let mut placed: Vec<PlacedLodBadge<'_>> = Vec::new();
        if shown_scale >= SUBGRAPH_LOD_SCALE_THRESHOLD {
            return placed;
        }
        let (left, top, w, h) = self.viewbox;
        let (scale_x, scale_y) = (image_w / w, image_h / h);
        for ((sub_x, sub_y, sub_w, sub_h), label) in &self.subgraphs {
            let (shown_w, shown_h) = (sub_w * scale_x, sub_h * scale_y);
            if shown_w < SUBGRAPH_LOD_MIN_SCREEN.0 || shown_h < SUBGRAPH_LOD_MIN_SCREEN.1 {
                continue;
            }
            let max_w = (shown_w - 8.0).min(180.0).min((image_w - 4.0).max(20.0));
            let width = (estimated_label_width(label) + 14.0).clamp(32.0, max_w.max(32.0));
            let x = ((sub_x - left) * scale_x + 4.0).clamp(2.0, (image_w - width - 2.0).max(2.0));
            let y = ((sub_y - top) * scale_y + 4.0).clamp(2.0, (image_h - 20.0).max(2.0));
            let overlaps = placed.iter().any(|other| {
                x < other.x + other.width + 2.0
                    && x + width + 2.0 > other.x
                    && (y - other.y).abs() < 20.0
            });
            if !overlaps {
                placed.push(PlacedLodBadge { x, y, width, label });
            }
        }
        placed
    }
}

pub(super) fn should_show_hover_callout(shown_scale: f32) -> bool {
    shown_scale * DIAGRAM_NATURAL_FONT_PX < CALLOUT_MAX_FONT_CSS_PX
}

fn estimated_label_width(label: &str) -> f32 {
    let width = |c| match c {
        '\u{1100}'.. => 11.0,
        'W' | 'M' | 'Q' | 'G' | 'O' | '@' => 8.8,
        _ => 6.6,
    };
    label.chars().map(width).sum()
}

pub(super) fn build_hit_index(layout: &Layout, svg: &str) -> Option<Arc<DiagramHitIndex>> {
    let (width, height) = parse_svg_dimensions(svg);
    let viewbox = find_svg_open_tag(svg)
        .and_then(|(start, end)| parse_viewbox_rect(&svg[start..=end]))
        .unwrap_or((0.0, 0.0, width, height));
    let every_subgraph = collect_subgraphs(layout, MAX_HIT_BOXES);
    let mut subgraphs = every_subgraph.clone();
    subgraphs.sort_by(|a, b| area(b.0).total_cmp(&area(a.0)));
    subgraphs.truncate(MAX_SUBGRAPH_LOD_BADGES);

    let mut boxes = Vec::new();
    let mut used_ids: HashMap<String, usize> = HashMap::new();
    let mut add =
        |node_id: Option<&str>, rect: Rect, title: String, parent: Option<String>, kind| {
            let is_subgraph = kind == HitBoxKind::Subgraph;
            let cap = if is_subgraph {
                MAX_HIT_BOXES
            } else {
                MAX_HIT_BOXES - subgraphs.len()
            };
            if boxes.len() >= cap || !is_drawn(rect) || title.is_empty() {
                return;
            }
            let min_area = if is_subgraph { area(rect) + 1.0 } else { 0.0 };
            let around = every_subgraph
                .iter()
                .filter(|(outer, _)| contains(*outer, center(rect)) && area(*outer) > min_area);
            let nearest = around.min_by(|a, b| area(a.0).total_cmp(&area(b.0)));
            let base_id = node_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| slug_node_id(&title, boxes.len()));
            let resolved_id = unique_node_id(&mut used_ids, base_id);
            boxes.push(DiagramHitBox {
                node_id: resolved_id,
                rect,
                title,
                parent_subgraph: parent.or_else(|| nearest.map(|(_, label)| label.clone())),
                kind,
            });
        };
    for (id, node) in layout.nodes.iter().filter(|(_, node)| !node.hidden) {
        let owners = layout.subgraphs.iter().enumerate().filter_map(|(at, sub)| {
            let label = first_line(&sub.label_block.lines, &sub.label);
            let size = (sub.nodes.len(), (sub.width * sub.height).to_bits());
            (sub.nodes.contains(id) && !label.is_empty()).then_some((size, Reverse(at), label))
        });
        let owner = owners.min_by_key(|(size, at, _)| (*size, *at));
        let rect = (node.x, node.y, node.width, node.height);
        let owner = owner.map(|(.., label)| label);
        add(
            Some(id.as_str()),
            rect,
            joined(&node.label.lines),
            owner,
            HitBoxKind::Node,
        );
    }
    push_diagram_boxes(&layout.diagram, &mut |rect, title, kind| {
        add(None, rect, title, None, kind);
    });
    for (label, at) in layout.edges.iter().flat_map(edge_labels) {
        let size = (
            (label.width + 12.0).max(20.0),
            (label.height + 8.0).max(16.0),
        );
        let rect = around(at, size.0, size.1);
        add(
            None,
            rect,
            joined(&label.lines),
            None,
            HitBoxKind::EdgeLabel,
        );
    }
    for (rect, label) in &subgraphs {
        add(None, *rect, label.clone(), None, HitBoxKind::Subgraph);
    }
    (!boxes.is_empty()).then(|| {
        Arc::new(DiagramHitIndex {
            viewbox,
            boxes,
            subgraphs,
        })
    })
}

fn unique_node_id(used: &mut HashMap<String, usize>, base: String) -> String {
    let count = used.entry(base.clone()).or_insert(0);
    *count += 1;
    if *count == 1 {
        return base;
    }
    let mut n = *count;
    loop {
        let candidate = format!("{base}-{n}");
        if !used.contains_key(&candidate) {
            used.insert(candidate.clone(), 1);
            return candidate;
        }
        n += 1;
    }
}

fn slug_node_id(title: &str, fallback_idx: usize) -> String {
    let clean: String = title
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    let trimmed = clean.trim_matches('-');
    if trimmed.is_empty() {
        format!("node-{fallback_idx}")
    } else {
        trimmed.chars().take(48).collect()
    }
}
