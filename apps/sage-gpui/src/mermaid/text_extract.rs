use gpui::{Hsla, SharedString};
use mermaid_rs_renderer::Layout;
use mermaid_rs_renderer::layout::{DiagramData, EdgeLayout, TextBlock};

use super::svg_safe::{
    Rect, Tag, extract_attr, find_svg_open_tag, parse_svg_dimensions, parse_viewbox_rect,
    skip_xml_special,
};
use super::text_parse::{
    GroupState, TextProps, find_close_tag, is_opaque_container, parse_svg_color, parse_svg_len,
    plain_text,
};
pub use super::text_parse::{TextAnchor, TextBaseline};

pub const NATIVE_TEXT_MIN_CSS_PX: f32 = 6.0;
pub const MAX_NATIVE_TEXT_RUNS: usize = 1500;

#[derive(Debug, Clone, PartialEq)]
pub struct DiagramTextRun {
    pub x: f32,
    pub y: f32,
    pub font_size: f32,
    pub font_weight: u16,
    pub italic: bool,
    pub anchor: TextAnchor,
    pub baseline: TextBaseline,
    pub color: Hsla,
    pub text: SharedString,
    pub max_width_svg: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiagramTextOverlay {
    pub viewbox: Rect,
    pub runs: Vec<DiagramTextRun>,
}

impl DiagramTextOverlay {
    pub fn estimated_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.runs.capacity() * std::mem::size_of::<DiagramTextRun>()
            + self.runs.iter().map(|r| r.text.len()).sum::<usize>()
    }
}

pub(super) fn edge_labels(edge: &EdgeLayout) -> impl Iterator<Item = (&TextBlock, (f32, f32))> {
    [
        (&edge.label, edge.label_anchor),
        (&edge.start_label, edge.start_label_anchor),
        (&edge.end_label, edge.end_label_anchor),
    ]
    .into_iter()
    .filter_map(|(label, anchor)| Some((label.as_ref()?, anchor?)))
}

pub(super) fn around((x, y): (f32, f32), w: f32, h: f32) -> Rect {
    (x - w * 0.5, y - h * 0.5, w, h)
}

pub(super) fn extract_layout_text_bounds(layout: &Layout) -> Vec<Rect> {
    let nodes = layout.nodes.values().filter(|node| !node.hidden);
    let mut boxes: Vec<Rect> = nodes.map(|n| (n.x, n.y, n.width, n.height)).collect();
    let labels = layout.edges.iter().flat_map(edge_labels);
    boxes.extend(labels.map(|(label, at)| around(at, label.width + 12.0, label.height + 12.0)));
    match &layout.diagram {
        DiagramData::Graph { state_notes } => {
            boxes.extend(state_notes.iter().map(|n| (n.x, n.y, n.width, n.height)));
        }
        DiagramData::Sequence(seq) => {
            boxes.extend(seq.footboxes.iter().map(|f| (f.x, f.y, f.width, f.height)));
            boxes.extend(seq.notes.iter().map(|n| (n.x, n.y, n.width, n.height)));
        }
        DiagramData::C4(c4) => {
            boxes.extend(c4.shapes.iter().map(|s| (s.x, s.y, s.width, s.height)));
        }
        _ => {}
    }
    boxes
        .retain(|&(x, y, w, h)| [x, y, w, h].into_iter().all(f32::is_finite) && w > 0.0 && h > 0.0);
    boxes
}

pub fn split_shapes_and_text_runs(
    svg: &[u8],
    layout_boxes: &[Rect],
    default_text_hex: &str,
) -> Option<(Vec<u8>, DiagramTextOverlay)> {
    let text = std::str::from_utf8(svg).ok()?;
    let (svg_start, svg_end) = find_svg_open_tag(text)?;
    if !text.contains("</svg>") {
        return None;
    }
    let (width, height) = parse_svg_dimensions(text);
    let viewbox =
        parse_viewbox_rect(&text[svg_start..=svg_end]).unwrap_or((0.0, 0.0, width, height));
    let default_color = parse_svg_color(default_text_hex).unwrap_or(gpui::white());
    let mut shapes = String::with_capacity(text.len());
    let mut runs = Vec::new();
    let mut groups = vec![GroupState::root(default_color)];
    let (mut opaque_depth, mut rest) = (0usize, text);

    while let Some(at) = rest.find('<') {
        shapes.push_str(&rest[..at]);
        rest = &rest[at..];
        let mut len;
        if let Some(skipped) = skip_xml_special(rest) {
            len = skipped.ok()?;
        } else if let Some(closed) = rest.strip_prefix("</") {
            len = Tag::read(rest)?.len;
            let name = closed[..len - 3].trim();
            if name.eq_ignore_ascii_case("g") {
                groups.pop()?;
            } else if is_opaque_container(name) {
                opaque_depth = opaque_depth.checked_sub(1)?;
            }
        } else {
            let tag = Tag::read(rest)?;
            len = tag.len;
            let is = |name| tag.name.eq_ignore_ascii_case(name);
            if tag.closes_itself() {
            } else if is("style") {
                len += find_close_tag(&rest[len..], "style")?;
            } else if is("g") {
                groups.push(groups.last()?.child(tag.attrs));
            } else if is_opaque_container(tag.name) {
                opaque_depth += 1;
            } else if is("text") {
                let end = find_close_tag(&rest[len..], "text")?;
                let body = &rest[len..len + end - "</text>".len()];
                len += end;
                if body.to_ascii_lowercase().contains("<text") {
                    return None;
                }
                let found = (opaque_depth == 0)
                    .then(|| text_runs(tag.attrs, body, groups.last()?, layout_boxes))
                    .flatten();
                if let Some(mut found) = found.filter(|found| !found.is_empty()) {
                    runs.append(&mut found);
                    if runs.len() > MAX_NATIVE_TEXT_RUNS {
                        return None;
                    }
                    rest = &rest[len..];
                    continue;
                }
            }
        }
        shapes.push_str(&rest[..len]);
        rest = &rest[len..];
    }
    shapes.push_str(rest);
    (groups.len() == 1 && opaque_depth == 0 && !runs.is_empty())
        .then(|| (shapes.into_bytes(), DiagramTextOverlay { viewbox, runs }))
}

fn text_runs(
    attrs: &str,
    body: &str,
    group: &GroupState,
    boxes: &[Rect],
) -> Option<Vec<DiagramTextRun>> {
    let props = group.text_props(attrs)?;
    let length = |attrs, name, em| match extract_attr(attrs, name) {
        Some(raw) => parse_svg_len(raw, em).map(Some),
        None => Some(None),
    };
    let start = |name| Some(length(attrs, name, props.fs)?.unwrap_or(0.0));
    let (mut x, mut y) = (
        start("x")? + group.tx,
        start("y")? + group.ty + start("dy")?,
    );
    let mut runs = Vec::new();
    let mut add = |x, y, props, raw| {
        let text = plain_text(raw);
        if !text.is_empty() {
            runs.push(text_run((x, y), props, text, boxes));
        }
    };
    if !body.contains('<') {
        add(x, y, props, body);
        return Some(runs);
    }
    let (mut rest, mut is_first) = (body.trim_start(), true);
    while !rest.is_empty() {
        if rest.starts_with("<!--") {
            rest = rest[skip_xml_special(rest)?.ok()?..].trim_start();
            continue;
        }
        let tag = Tag::read(rest).filter(|_| rest.starts_with('<'))?;
        if !tag.name.eq_ignore_ascii_case("tspan") {
            return None;
        }
        rest = &rest[tag.len..];
        let mut inner = "";
        if !tag.closes_itself() {
            let end = find_close_tag(rest, "tspan")?;
            inner = &rest[..end - "</tspan>".len()];
            rest = &rest[end..];
        }
        if inner.contains('<') {
            return None;
        }
        let props = group.span_props(tag.attrs, props)?;
        let [to_x, to_y, dx, dy] = ["x", "y", "dx", "dy"].map(|n| length(tag.attrs, n, props.fs));
        let (to_x, to_y, dx, dy) = (to_x?, to_y?, dx?, dy?);
        if !is_first && to_x.or(to_y).or(dx).or(dy).is_none() {
            return None;
        }
        x = to_x.map_or(x, |to| to + group.tx) + dx.unwrap_or(0.0);
        y = to_y.map_or(y, |to| to + group.ty) + dy.unwrap_or(0.0);
        is_first = false;
        add(x, y, props, inner);
        rest = rest.trim_start();
    }
    Some(runs)
}

fn text_run((x, y): (f32, f32), p: TextProps, text: String, boxes: &[Rect]) -> DiagramTextRun {
    let max_width_svg = boxes
        .iter()
        .filter(|&&(left, top, w, h)| x >= left && x <= left + w && y >= top && y <= top + h)
        .min_by(|a, b| (a.2 * a.3).total_cmp(&(b.2 * b.3)))
        .map(|&(left, _, w, _)| {
            let (before, after) = (x - left, (left + w) - x);
            let room = match p.anchor {
                TextAnchor::Start => after - 4.0,
                TextAnchor::End => before - 4.0,
                TextAnchor::Middle => 2.0 * before.min(after) - 8.0,
            };
            room.clamp(16.0, (w - 8.0).max(16.0))
        });
    DiagramTextRun {
        x,
        y,
        font_size: p.fs,
        font_weight: p.weight,
        italic: p.italic,
        anchor: p.anchor,
        baseline: p.baseline,
        color: p.color.opacity(p.opacity),
        text: text.into(),
        max_width_svg,
    }
}
