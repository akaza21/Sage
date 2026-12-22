//! Pure-Rust Mermaid SVG `<text>` extraction and shapes-only splitter for native GPUI
//! DirectWrite ClearType / CoreText text rendering (`DIAGRAM-FIT-2`).

use gpui::{Hsla, SharedString};
use mermaid_rs_renderer::layout::DiagramData;

use super::svg_safe::{
    extract_attr, find_svg_open_tag, find_tag_close, parse_svg_dimensions, parse_viewbox_rect,
};
use super::text_parse::{
    GroupState, TextProps, collapse_svg_whitespace, find_close_tag, is_hidden_attrs,
    is_opaque_container, parse_svg_color, parse_svg_len, parse_text_props, skip_xml_special,
    unescape_xml,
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
    pub viewbox: (f32, f32, f32, f32),
    pub runs: Vec<DiagramTextRun>,
}

impl DiagramTextOverlay {
    /// Estimated heap footprint (run structs + UTF-8 text bytes) for cache budget accounting (`DF2-7`).
    pub fn estimated_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.runs.capacity() * std::mem::size_of::<DiagramTextRun>()
            + self.runs.iter().map(|r| r.text.len()).sum::<usize>()
    }
}

/// Collects post-tightened inner box bounds `(x, y, w, h)` from `mermaid_rs_renderer::Layout`
/// so native OS font shaping can safety-clamp labels inside node/note/edge-pill borders.
pub fn extract_layout_text_bounds(
    layout: &mermaid_rs_renderer::Layout,
) -> Vec<(f32, f32, f32, f32)> {
    let mut boxes = Vec::new();
    let mut add = |x: f32, y: f32, w: f32, h: f32| {
        if x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 {
            boxes.push((x, y, w, h));
        }
    };
    for n in layout.nodes.values().filter(|n| !n.hidden) {
        add(n.x, n.y, n.width, n.height);
    }
    for e in &layout.edges {
        for (lbl, anchor) in [
            (&e.label, e.label_anchor),
            (&e.start_label, e.start_label_anchor),
            (&e.end_label, e.end_label_anchor),
        ] {
            if let (Some(tb), Some((ax, ay))) = (lbl, anchor) {
                let (w, h) = (tb.width + 12.0, tb.height + 12.0);
                add(ax - w * 0.5, ay - h * 0.5, w, h);
            }
        }
    }
    match &layout.diagram {
        DiagramData::Graph { state_notes } => {
            for n in state_notes {
                add(n.x, n.y, n.width, n.height);
            }
        }
        DiagramData::Sequence(seq) => {
            for f in &seq.footboxes {
                add(f.x, f.y, f.width, f.height);
            }
            for n in &seq.notes {
                add(n.x, n.y, n.width, n.height);
            }
        }
        DiagramData::C4(c4) => {
            for s in &c4.shapes {
                add(s.x, s.y, s.width, s.height);
            }
        }
        _ => {}
    }
    boxes
}

/// Splits a post-theme Mermaid SVG into `(shapes_svg, DiagramTextOverlay)` in a single pass.
/// Leaves rotated/transformed/hidden/translucent/`lengthAdjust`/`<textPath>` labels in `shapes_svg`
/// as fallback-in-place, and fails closed (`None`) on empty runs, `> MAX_NATIVE_TEXT_RUNS`, or malformed XML.
pub fn split_shapes_and_text_runs(
    svg: &[u8],
    layout_boxes: &[(f32, f32, f32, f32)],
    default_text_hex: &str,
) -> Option<(Vec<u8>, DiagramTextOverlay)> {
    let text = std::str::from_utf8(svg).ok()?;
    let (svg_start, svg_end) = find_svg_open_tag(text)?;
    if !text.contains("</svg>") {
        return None;
    }
    let (iw, ih) = parse_svg_dimensions(text);
    let viewbox = parse_viewbox_rect(&text[svg_start..=svg_end]).unwrap_or((0.0, 0.0, iw, ih));
    let def_col = parse_svg_color(default_text_hex, 1.0).unwrap_or(gpui::white());
    let (mut shapes, mut runs, mut groups) = (
        String::with_capacity(text.len()),
        Vec::new(),
        Vec::<GroupState>::new(),
    );
    let (mut opaque_d, mut pos) = (0usize, 0usize);

    while let Some(rel) = text[pos..].find('<') {
        let start = pos + rel;
        shapes.push_str(&text[pos..start]);
        let rest = &text[start..];
        if let Some(res) = skip_xml_special(rest, start) {
            let next = res?;
            shapes.push_str(&text[start..next]);
            pos = next;
            continue;
        }
        let close = find_tag_close(rest)?;
        let (tag_full, tag_end) = (&rest[..=close], start + close + 1);
        if rest.starts_with("</") {
            let close_name = rest[2..close].trim();
            if close_name.eq_ignore_ascii_case("g") {
                groups.pop()?;
            } else if is_opaque_container(close_name) {
                opaque_d = opaque_d.checked_sub(1)?;
            }
            shapes.push_str(tag_full);
            pos = tag_end;
            continue;
        }
        let inner = &rest[1..close];
        let ne = inner
            .bytes()
            .position(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>'))
            .unwrap_or(inner.len());
        let (name, attrs) = (&inner[..ne], &inner[ne..]);
        let self_close = attrs.trim_end().ends_with('/');
        if !self_close && name.eq_ignore_ascii_case("style") {
            let next = tag_end + find_close_tag(&text[tag_end..], "style")?;
            shapes.push_str(&text[start..next]);
            pos = next;
        } else if !self_close && name.eq_ignore_ascii_case("g") {
            let cur = groups.last().copied().unwrap_or_default();
            groups.push(cur.child(attrs));
            shapes.push_str(tag_full);
            pos = tag_end;
        } else if !self_close && is_opaque_container(name) {
            opaque_d += 1;
            shapes.push_str(tag_full);
            pos = tag_end;
        } else if !self_close && name.eq_ignore_ascii_case("text") {
            let crel = find_close_tag(&text[tag_end..], "text")?;
            let (body_end, elem_end) = (tag_end + crel - "</text>".len(), tag_end + crel);
            let body = &text[tag_end..body_end];
            if body.to_ascii_lowercase().contains("<text") {
                return None;
            }
            let cur = groups.last().copied().unwrap_or_default();
            let style = extract_attr(attrs, "style").unwrap_or("");
            let ok = !cur.fallback
                && opaque_d == 0
                && !is_hidden_attrs(attrs, style)
                && extract_attr(attrs, "transform").is_none()
                && extract_attr(attrs, "lengthadjust").is_none()
                && !body.to_ascii_lowercase().contains("<textpath");
            let extracted = ok
                .then(|| extract_text_el(attrs, body, cur, def_col, layout_boxes))
                .flatten();
            match extracted {
                Some(mut got) if !got.is_empty() => {
                    if runs.len().saturating_add(got.len()) > MAX_NATIVE_TEXT_RUNS {
                        return None;
                    }
                    runs.append(&mut got);
                }
                _ => shapes.push_str(&text[start..elem_end]),
            }
            pos = elem_end;
        } else {
            shapes.push_str(tag_full);
            pos = tag_end;
        }
    }
    shapes.push_str(&text[pos..]);
    if !groups.is_empty() || opaque_d != 0 || runs.is_empty() || runs.len() > MAX_NATIVE_TEXT_RUNS {
        return None;
    }
    Some((shapes.into_bytes(), DiagramTextOverlay { viewbox, runs }))
}

fn extract_text_el(
    attrs: &str,
    body: &str,
    grp: GroupState,
    def_col: Hsla,
    boxes: &[(f32, f32, f32, f32)],
) -> Option<Vec<DiagramTextRun>> {
    let props = parse_text_props(attrs, None, grp, def_col)?;
    let bx = extract_attr(attrs, "x").map_or(Some(0.0), |v| parse_svg_len(v, props.fs))? + grp.tx;
    let mut by =
        extract_attr(attrs, "y").map_or(Some(0.0), |v| parse_svg_len(v, props.fs))? + grp.ty;
    if let Some(dy) = extract_attr(attrs, "dy") {
        by += parse_svg_len(dy, props.fs)?;
    }
    let mut out = Vec::new();
    if !body.contains('<') {
        let s = collapse_svg_whitespace(&unescape_xml(body));
        if !s.is_empty() {
            out.push(build_run(bx, by, props, s, boxes));
        }
        return Some(out);
    }
    let (mut cx, mut cy, mut pos, mut count) = (bx, by, 0usize, 0usize);
    while let Some(rel) = body[pos..].find('<') {
        if !body[pos..pos + rel].trim().is_empty() {
            return None;
        }
        let start = pos + rel;
        let rest = &body[start..];
        if let Some(after) = rest.strip_prefix("<!--") {
            pos = start + 4 + after.find("-->")? + 3;
            continue;
        }
        let close = find_tag_close(rest)?;
        let inner = &rest[1..close];
        let ne = inner
            .bytes()
            .position(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>'))
            .unwrap_or(inner.len());
        if !inner[..ne].eq_ignore_ascii_case("tspan") {
            return None;
        }
        let (ta, tag_end) = (&inner[ne..], start + close + 1);
        let (tb, next) = if ta.trim_end().ends_with('/') {
            ("", tag_end)
        } else {
            let r = find_close_tag(&body[tag_end..], "tspan")?;
            (&body[tag_end..tag_end + r - "</tspan>".len()], tag_end + r)
        };
        if tb.contains('<') {
            return None;
        }
        let tp = parse_text_props(ta, Some(props), grp, def_col)?;
        let (ax, ay, adx, ady) = (
            extract_attr(ta, "x"),
            extract_attr(ta, "y"),
            extract_attr(ta, "dx"),
            extract_attr(ta, "dy"),
        );
        if count > 0 && ax.is_none() && ay.is_none() && adx.is_none() && ady.is_none() {
            return None;
        }
        if let Some(v) = ax {
            cx = parse_svg_len(v, tp.fs)? + grp.tx;
        }
        if let Some(v) = ay {
            cy = parse_svg_len(v, tp.fs)? + grp.ty;
        }
        if let Some(v) = adx {
            cx += parse_svg_len(v, tp.fs)?;
        }
        if let Some(v) = ady {
            cy += parse_svg_len(v, tp.fs)?;
        }
        count += 1;
        let s = collapse_svg_whitespace(&unescape_xml(tb));
        if !s.is_empty() {
            out.push(build_run(cx, cy, tp, s, boxes));
        }
        pos = next;
    }
    body[pos..].trim().is_empty().then_some(out)
}

fn build_run(
    x: f32,
    y: f32,
    p: TextProps,
    text: String,
    boxes: &[(f32, f32, f32, f32)],
) -> DiagramTextRun {
    // Anchor-relative horizontal budget so Start/End columns never cross entity borders (`DF2-4`).
    let max_width_svg = boxes
        .iter()
        .filter(|&&(bx, by, bw, bh)| x >= bx && x <= bx + bw && y >= by && y <= by + bh)
        .min_by(|a, b| (a.2 * a.3).total_cmp(&(b.2 * b.3)))
        .map(|&(bx, _, bw, _)| {
            let avail = match p.anchor {
                TextAnchor::Start => (bx + bw) - x - 4.0,
                TextAnchor::End => x - bx - 4.0,
                TextAnchor::Middle => 2.0 * (x - bx).min((bx + bw) - x) - 8.0,
            };
            avail.clamp(16.0, (bw - 8.0).max(16.0))
        });
    DiagramTextRun {
        x,
        y,
        font_size: p.fs,
        font_weight: p.weight,
        italic: p.italic,
        anchor: p.anchor,
        baseline: p.baseline,
        color: p.color,
        text: SharedString::from(text),
        max_width_svg,
    }
}
