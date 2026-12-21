//! Pure-Rust Mermaid SVG `<text>` extraction and shapes-only splitter for native GPUI
//! DirectWrite ClearType / CoreText text rendering (`DIAGRAM-FIT-2`).

use gpui::Hsla;
use mermaid_rs_renderer::layout::DiagramData;

#[path = "text_parse.rs"]
mod parse;

use self::parse::{
    find_close_tag, parse_anchor, parse_baseline, parse_pure_translate, parse_svg_color,
    parse_svg_len, parse_weight, skip_xml_special, style_prop, unescape_xml,
};
use super::normalize::DIAGRAM_NATURAL_FONT_PX;
use super::svg_safe::{
    extract_attr, find_svg_open_tag, find_tag_close, parse_svg_dimensions, parse_viewbox_rect,
};

pub const NATIVE_TEXT_MIN_CSS_PX: f32 = 6.0;
pub const MAX_NATIVE_TEXT_RUNS: usize = 1500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAnchor {
    Start,
    Middle,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextBaseline {
    Alphabetic,
    Middle,
    Central,
    Hanging,
}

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
    pub text: String,
    pub max_width_svg: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiagramTextOverlay {
    pub viewbox: (f32, f32, f32, f32),
    pub runs: Vec<DiagramTextRun>,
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
            state_notes
                .iter()
                .for_each(|n| add(n.x, n.y, n.width, n.height));
        }
        DiagramData::Sequence(seq) => {
            seq.footboxes
                .iter()
                .for_each(|f| add(f.x, f.y, f.width, f.height));
            seq.notes
                .iter()
                .for_each(|n| add(n.x, n.y, n.width, n.height));
        }
        DiagramData::C4(c4) => {
            c4.shapes
                .iter()
                .for_each(|s| add(s.x, s.y, s.width, s.height));
        }
        _ => {}
    }
    boxes
}

#[derive(Clone, Copy)]
struct GroupFrame(f32, f32, bool, bool);

#[derive(Clone, Copy)]
struct TextProps {
    fs: f32,
    weight: u16,
    italic: bool,
    anchor: TextAnchor,
    baseline: TextBaseline,
    color: Hsla,
    opacity: f32,
}

/// Splits a post-theme Mermaid SVG into `(shapes_svg, DiagramTextOverlay)` in a single pass.
/// Leaves rotated/transformed/`lengthAdjust`/`<textPath>` labels in `shapes_svg` as fallback-in-place,
/// and fails closed (`None`) on empty runs, `> MAX_NATIVE_TEXT_RUNS`, or malformed XML.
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
    let (mut shapes, mut runs, mut groups) =
        (String::with_capacity(text.len()), Vec::new(), Vec::new());
    let (mut tx, mut ty) = (0.0f32, 0.0f32);
    let (mut non_tf, mut edge_d, mut opaque_d, mut pos) = (0usize, 0usize, 0usize, 0usize);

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
                let GroupFrame(dx, dy, ntf, el) = groups.pop()?;
                (tx, ty) = (tx - dx, ty - dy);
                (non_tf, edge_d) = (non_tf - usize::from(ntf), edge_d - usize::from(el));
            } else if close_name.eq_ignore_ascii_case("defs")
                || close_name.eq_ignore_ascii_case("marker")
            {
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
            let (dx, dy, ntf) = extract_attr(attrs, "transform").map_or((0.0, 0.0, false), |tf| {
                parse_pure_translate(tf).map_or((0.0, 0.0, true), |(x, y)| (x, y, false))
            });
            let el = extract_attr(attrs, "class")
                .is_some_and(|c| c.split_ascii_whitespace().any(|t| t == "edgeLabel"));
            (tx, ty) = (tx + dx, ty + dy);
            (non_tf, edge_d) = (non_tf + usize::from(ntf), edge_d + usize::from(el));
            groups.push(GroupFrame(dx, dy, ntf, el));
            shapes.push_str(tag_full);
            pos = tag_end;
        } else if !self_close
            && (name.eq_ignore_ascii_case("defs") || name.eq_ignore_ascii_case("marker"))
        {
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
            let ok = non_tf == 0
                && opaque_d == 0
                && extract_attr(attrs, "transform").is_none()
                && extract_attr(attrs, "lengthadjust").is_none()
                && !body.to_ascii_lowercase().contains("<textpath");
            let extracted = ok
                .then(|| extract_text_el(attrs, body, (tx, ty), edge_d > 0, def_col, layout_boxes))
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
    off: (f32, f32),
    in_edge: bool,
    def_col: Hsla,
    boxes: &[(f32, f32, f32, f32)],
) -> Option<Vec<DiagramTextRun>> {
    let bx = extract_attr(attrs, "x")
        .map_or(Some(0.0), |v| parse_svg_len(v, DIAGRAM_NATURAL_FONT_PX))?
        + off.0;
    let mut by = extract_attr(attrs, "y")
        .map_or(Some(0.0), |v| parse_svg_len(v, DIAGRAM_NATURAL_FONT_PX))?
        + off.1;
    let props = parse_text_props(attrs, None, in_edge, def_col)?;
    if let Some(dy) = extract_attr(attrs, "dy") {
        by += parse_svg_len(dy, props.fs)?;
    }
    let mut out = Vec::new();
    if !body.contains('<') {
        let s = unescape_xml(body);
        if !s.trim().is_empty() {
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
        let tp = parse_text_props(ta, Some(props), in_edge, def_col)?;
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
            cx = parse_svg_len(v, tp.fs)? + off.0;
        }
        if let Some(v) = ay {
            cy = parse_svg_len(v, tp.fs)? + off.1;
        }
        if let Some(v) = adx {
            cx += parse_svg_len(v, tp.fs)?;
        }
        if let Some(v) = ady {
            cy += parse_svg_len(v, tp.fs)?;
        }
        count += 1;
        let s = unescape_xml(tb);
        if !s.trim().is_empty() {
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
    let max_width_svg = boxes
        .iter()
        .filter(|&&(bx, by, bw, bh)| x >= bx && x <= bx + bw && y >= by && y <= by + bh)
        .min_by(|a, b| (a.2 * a.3).total_cmp(&(b.2 * b.3)))
        .map(|&(_, _, bw, _)| (bw - 8.0).max(16.0));
    DiagramTextRun {
        x,
        y,
        font_size: p.fs,
        font_weight: p.weight,
        italic: p.italic,
        anchor: p.anchor,
        baseline: p.baseline,
        color: p.color,
        text,
        max_width_svg,
    }
}

fn parse_text_props(
    attrs: &str,
    parent: Option<TextProps>,
    in_edge: bool,
    def_col: Hsla,
) -> Option<TextProps> {
    let style = extract_attr(attrs, "style").unwrap_or("");
    let get = |k: &str| style_prop(style, k).or_else(|| extract_attr(attrs, k));
    let base_fs = parent.map_or(DIAGRAM_NATURAL_FONT_PX, |p| p.fs);
    let fs =
        get("font-size").map_or(Some(base_fs), |v| Some(parse_svg_len(v, base_fs)?.max(1.0)))?;
    let weight = get("font-weight").map_or_else(|| parent.map_or(500, |p| p.weight), parse_weight);
    let italic = get("font-style").map_or_else(
        || parent.is_some_and(|p| p.italic),
        |v| v.eq_ignore_ascii_case("italic") || v.eq_ignore_ascii_case("oblique"),
    );
    let anchor = get("text-anchor").map_or_else(
        || parent.map_or(TextAnchor::Start, |p| p.anchor),
        parse_anchor,
    );
    let baseline = get("dominant-baseline").map_or_else(
        || parent.map_or(TextBaseline::Alphabetic, |p| p.baseline),
        parse_baseline,
    );
    let opacity = get("fill-opacity").map_or(Some(parent.map_or(1.0, |p| p.opacity)), |v| {
        v.trim().parse::<f32>().ok().map(|o| o.clamp(0.0, 1.0))
    })?;
    let color = if let Some(sf) = style_prop(style, "fill") {
        parse_svg_color(sf, opacity)?
    } else if in_edge && parent.is_none() {
        Hsla {
            a: (def_col.a * opacity).clamp(0.0, 1.0),
            ..def_col
        }
    } else if let Some(af) = extract_attr(attrs, "fill") {
        parse_svg_color(af, opacity)?
    } else if let Some(p) = parent {
        let ba = if p.opacity > 0.0 {
            p.color.a / p.opacity
        } else {
            p.color.a
        };
        Hsla {
            a: (ba * opacity).clamp(0.0, 1.0),
            ..p.color
        }
    } else {
        Hsla {
            a: (def_col.a * opacity).clamp(0.0, 1.0),
            ..def_col
        }
    };
    Some(TextProps {
        fs,
        weight,
        italic,
        anchor,
        baseline,
        color,
        opacity,
    })
}
