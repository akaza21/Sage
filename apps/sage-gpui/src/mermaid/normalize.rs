//! Mermaid source normalization (edge-label quote stripping), high-contrast theme SVG styling,
//! and readable minimum display-scale math for wide flowcharts (`S-21`).

use gpui::Hsla;
use mermaid_rs_renderer::Graph;

use super::svg_safe::MAX_DISPLAY_H;
use super::zoom_pan::{MAX_ZOOM, MIN_ZOOM};
use crate::theme::{SagePalette, format_rgb_hex};

/// Minimum legible initial/fit scale for diagrams (at 14px font -> ~10.1px minimum text).
pub const MIN_READABLE_DIAGRAM_SCALE: f32 = 0.72;
pub const MAX_INLINE_RASTER_EDGE: f32 = 1600.0;
pub const MAX_INLINE_RASTER_PIXELS: f32 = 750_000.0;
pub const MAX_LIGHTBOX_RASTER_EDGE: f32 = 3200.0;
pub const MAX_LIGHTBOX_RASTER_PIXELS: f32 = 3_500_000.0;

fn clamp_raster_pixels(mut px_w: f32, mut px_h: f32, max_edge: f32, max_pixels: f32) -> (i32, i32) {
    let edge_scale = (max_edge / px_w).min(max_edge / px_h).min(1.0);
    px_w *= edge_scale;
    px_h *= edge_scale;
    let area = px_w * px_h;
    if area > max_pixels {
        let area_scale = (max_pixels / area).sqrt();
        px_w *= area_scale;
        px_h *= area_scale;
    }
    (
        px_w.round().clamp(1.0, max_edge) as i32,
        px_h.round().clamp(1.0, max_edge) as i32,
    )
}

/// Computes inline raster pixel dimensions from the diagram's displayed CSS size (capped to
/// card width and display height without upscaling) multiplied by the window scale factor.
pub fn compute_inline_raster_size(
    intrinsic_w: f32,
    intrinsic_h: f32,
    max_display_w: f32,
    max_display_h: f32,
    scale_factor: f32,
) -> (i32, i32) {
    let (w, h) = (intrinsic_w.max(1.0), intrinsic_h.max(1.0));
    let cap_w = max_display_w.clamp(160.0, 960.0);
    let cap_h = max_display_h.clamp(120.0, MAX_DISPLAY_H);
    let fit = (cap_w / w).min(cap_h / h).min(1.0);
    let scale = scale_factor.clamp(1.0, 2.5);
    clamp_raster_pixels(
        (w * fit * scale).max(64.0),
        (h * fit * scale).max(48.0),
        MAX_INLINE_RASTER_EDGE,
        MAX_INLINE_RASTER_PIXELS,
    )
}

/// Computes high-resolution raster dimensions for the Expand Lightbox zoom/pan view.
pub fn compute_lightbox_raster_size(
    intrinsic_w: f32,
    intrinsic_h: f32,
    scale_factor: f32,
) -> (i32, i32) {
    let (w, h) = (intrinsic_w.max(1.0), intrinsic_h.max(1.0));
    let scale = scale_factor.clamp(1.5, 2.5);
    clamp_raster_pixels(
        (w * scale).max(160.0),
        (h * scale).max(96.0),
        MAX_LIGHTBOX_RASTER_EDGE,
        MAX_LIGHTBOX_RASTER_PIXELS,
    )
}

pub const DIAGRAM_CANVAS_BG: &str = "transparent";

/// Diagram SVG hex colors derived directly from `SagePalette` theme tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagramThemeHex {
    pub node_fill: String,
    pub node_border: String,
    pub text: String,
    pub edge: String,
    pub edge_label_bg: String,
    pub secondary: String,
    pub cluster: String,
    pub accent: String,
    pub pie: [String; 12],
}

fn hsla_to_hex(color: Hsla) -> String {
    let rgb = color.to_rgb();
    let r = (rgb.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (rgb.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (rgb.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    format_rgb_hex((r << 16) | (g << 8) | b)
}

/// Derives quiet, high-contrast Mermaid diagram colors from `SagePalette` tokens.
pub fn diagram_theme_hex(dark: bool) -> DiagramThemeHex {
    let p = if dark {
        SagePalette::linear_charcoal()
    } else {
        SagePalette::light()
    };
    DiagramThemeHex {
        node_fill: hsla_to_hex(p.subcard),
        node_border: hsla_to_hex(p.hairline_strong),
        text: hsla_to_hex(p.text_primary),
        edge: hsla_to_hex(p.text_muted),
        edge_label_bg: hsla_to_hex(p.card),
        secondary: hsla_to_hex(p.row_selected),
        cluster: hsla_to_hex(p.input_bg),
        accent: hsla_to_hex(p.accent),
        pie: [
            hsla_to_hex(p.accent),
            hsla_to_hex(p.success),
            hsla_to_hex(p.warning),
            hsla_to_hex(p.danger),
            hsla_to_hex(p.accent_text),
            hsla_to_hex(p.brand_claude),
            hsla_to_hex(p.brand_codex),
            hsla_to_hex(p.brand_antigravity),
            hsla_to_hex(p.brand_pi),
            hsla_to_hex(p.diff_add),
            hsla_to_hex(p.diff_delete),
            hsla_to_hex(p.text_secondary),
        ],
    }
}

/// Computed display sizing for a diagram inside a `DiagramCanvas` viewport.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiagramDisplayLayout {
    pub base_width: f32,
    pub base_height: f32,
    pub display_width: f32,
    pub display_height: f32,
    pub effective_scale: f32,
    pub overflows_viewport: bool,
}

/// Computes readable diagram display dimensions:
/// - In Fit / initial view, clamps scale to at least `MIN_READABLE_DIAGRAM_SCALE` so wide
///   flowcharts never shrink into unreadable 4px micro-text and instead pan/scroll cleanly.
/// - At `100%` (non-fit zoom), uses true 1:1 intrinsic dimensions scaled by `zoom`.
pub fn compute_diagram_display_layout(
    intrinsic_w: f32,
    intrinsic_h: f32,
    avail_w: f32,
    avail_h: f32,
    fit_mode: bool,
    zoom: f32,
) -> DiagramDisplayLayout {
    let (w, h) = (intrinsic_w.max(1.0), intrinsic_h.max(1.0));
    let (aw, ah) = (avail_w.max(160.0), avail_h.max(96.0));
    let raw_fit = (aw / w).min(ah / h).min(1.0);
    if fit_mode {
        let effective_scale = raw_fit.clamp(MIN_READABLE_DIAGRAM_SCALE, 1.0);
        let display_width = (w * effective_scale).max(1.0);
        let display_height = (h * effective_scale).max(1.0);
        let overflows_viewport = display_width > aw + 1.0 || display_height > ah + 1.0;
        DiagramDisplayLayout {
            base_width: display_width,
            base_height: display_height,
            display_width,
            display_height,
            effective_scale,
            overflows_viewport,
        }
    } else {
        let effective_scale = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let display_width = (w * effective_scale).max(1.0);
        let display_height = (h * effective_scale).max(1.0);
        let overflows_viewport = display_width > aw + 1.0 || display_height > ah + 1.0;
        DiagramDisplayLayout {
            base_width: w,
            base_height: h,
            display_width,
            display_height,
            effective_scale,
            overflows_viewport,
        }
    }
}

/// Strips outer matching literal quotes (`"..."` / `'...'`) and stray unmatched leading/trailing
/// quotes from a Mermaid edge label while preserving genuine inner text.
pub fn strip_edge_label_quotes(raw: &str) -> String {
    let mut s = raw.trim();
    loop {
        if let Some(inner) = s
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .or_else(|| {
                s.strip_prefix('\'')
                    .and_then(|rest| rest.strip_suffix('\''))
            })
        {
            s = inner.trim();
            continue;
        }
        break;
    }
    if s.matches('"').count() == 1 {
        if let Some(rest) = s.strip_prefix('"') {
            s = rest.trim();
        } else if let Some(rest) = s.strip_suffix('"') {
            s = rest.trim();
        }
    }
    s.to_owned()
}

/// Normalizes flowchart edge-label quoting before `mermaid-rs-renderer` parses the diagram so
/// `-->|"text"|`, `--> |"text"|`, and `-->|text"|` render without literal quote glyphs or
/// malformed edge splits.
pub fn normalize_mermaid_source(source: &str, is_flowchart: bool) -> String {
    if !is_flowchart {
        return source.to_owned();
    }
    let mut out = String::with_capacity(source.len());
    for (idx, line) in source.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let clean_line = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = clean_line.trim_start();
        if trimmed.starts_with("%%") || trimmed.starts_with("click ") {
            out.push_str(clean_line);
        } else {
            out.push_str(&normalize_flowchart_line(clean_line));
        }
        if line.ends_with('\r') {
            out.push('\r');
        }
    }
    out
}

fn normalize_flowchart_line(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0usize;
    let mut bracket_depth: usize = 0;
    let mut in_bracket_quote: Option<u8> = None;

    while i < bytes.len() {
        let b = bytes[i];
        if bracket_depth > 0 {
            if let Some(q) = in_bracket_quote {
                if b == q {
                    in_bracket_quote = None;
                }
            } else if b == b'"' || b == b'\'' {
                in_bracket_quote = Some(b);
            } else if matches!(b, b'[' | b'(' | b'{') {
                bracket_depth += 1;
            } else if matches!(b, b']' | b')' | b'}') {
                bracket_depth = bracket_depth.saturating_sub(1);
            }
            let ch = line[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        if matches!(b, b'[' | b'(' | b'{') {
            bracket_depth = 1;
            out.push(b as char);
            i += 1;
            continue;
        }

        if b == b'|'
            && prev_non_ws_is_arrow(&out)
            && let Some(end_rel) = line[i + 1..].find('|')
        {
            let inner = &line[i + 1..i + 1 + end_rel];
            let cleaned = strip_edge_label_quotes(inner);
            // Remove stray spaces between arrow token and opening `|` so PIPE_LABEL_RE matches.
            while out.ends_with([' ', '\t']) {
                out.pop();
            }
            out.push('|');
            out.push_str(&cleaned);
            out.push('|');
            i = i + 1 + end_rel + 1;
            continue;
        }

        let ch = line[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn prev_non_ws_is_arrow(prefix: &str) -> bool {
    let trimmed = prefix.trim_end();
    if trimmed.is_empty() {
        return false;
    }
    let bytes = trimmed.as_bytes();
    let last = *bytes.last().unwrap_or(&0);
    if !matches!(last, b'>' | b'-' | b'=' | b'.' | b'o' | b'x') {
        return false;
    }
    let tail_start = trimmed
        .rfind(|c: char| c.is_ascii_whitespace() || matches!(c, ']' | ')' | '}' | ';'))
        .map_or(0, |idx| idx + 1);
    let tail = &trimmed[tail_start..];
    tail.contains("--") || tail.contains("==") || tail.contains("..") || tail.contains("->")
}

/// Cleans any residual literal quotes from parsed graph edge labels before layout computation.
pub(super) fn normalize_parsed_graph(graph: &mut Graph) {
    for edge in &mut graph.edges {
        clean_opt_label(&mut edge.label);
        clean_opt_label(&mut edge.start_label);
        clean_opt_label(&mut edge.end_label);
    }
}

fn clean_opt_label(slot: &mut Option<String>) {
    if let Some(raw) = slot.as_deref() {
        let cleaned = strip_edge_label_quotes(raw);
        if cleaned.is_empty() {
            *slot = None;
        } else {
            *slot = Some(cleaned);
        }
    }
}

/// Moves edge-label background pills (`<rect ... data-label-kind=...>`) and `<g class="edgeLabel">`
/// groups to the end of the root `<svg>` so edge labels always paint on top of both edges and nodes
/// with a visible theme-background pill (never occluded behind neighboring node boxes).
pub fn hoist_edge_labels_above_nodes(svg: &str) -> String {
    let Some(close_svg) = svg.rfind("</svg>") else {
        return svg.to_owned();
    };
    let head = &svg[..close_svg];
    let tail = &svg[close_svg..];
    let mut kept = String::with_capacity(svg.len());
    let mut hoisted = String::new();
    let mut i = 0usize;
    let bytes = head.as_bytes();
    while i < bytes.len() {
        if head[i..].starts_with("<rect ")
            && let Some(end_rel) = head[i..].find("/>")
        {
            let elem = &head[i..i + end_rel + 2];
            if elem.contains("data-label-kind=") {
                let upgraded = elem
                    .replacen("<rect ", "<rect class=\"edgeLabelBg\" ", 1)
                    .replace("fill-opacity=\"0.00\"", "fill-opacity=\"0.96\"")
                    .replace("stroke-opacity=\"0.00\"", "stroke-opacity=\"0.45\"")
                    .replace("rx=\"2\" ry=\"2\"", "rx=\"4\" ry=\"4\"");
                hoisted.push_str(&upgraded);
                i += end_rel + 2;
                continue;
            }
        }
        if head[i..].starts_with("<g class=\"edgeLabel\"")
            && let Some(close_rel) = find_matching_group_close(&head[i..])
        {
            hoisted.push_str(&head[i..i + close_rel]);
            i += close_rel;
            continue;
        }
        let ch = head[i..].chars().next().unwrap_or('\0');
        kept.push(ch);
        i += ch.len_utf8();
    }
    if hoisted.is_empty() {
        return svg.to_owned();
    }
    kept.push_str(&hoisted);
    kept.push_str(tail);
    kept
}

fn find_matching_group_close(slice: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < slice.len() {
        if slice[i..].starts_with("<g")
            && slice
                .as_bytes()
                .get(i + 2)
                .is_some_and(|b| matches!(b, b' ' | b'>' | b'/'))
        {
            depth += 1;
            i += 2;
        } else if slice[i..].starts_with("</g>") {
            depth = depth.saturating_sub(1);
            i += 4;
            if depth == 0 {
                return Some(i);
            }
        } else {
            let ch = slice[i..].chars().next()?;
            i += ch.len_utf8();
        }
    }
    None
}

/// Injects high-contrast theme-aware CSS rules into rendered Mermaid SVGs (strictly compliant
/// with `svg_safe::validate_diagram_svg` — no `opacity` or layer properties) and hoists edge
/// labels above nodes so labels never get clipped beneath adjacent node boxes.
pub fn inject_mermaid_theme_css(svg: &str, dark: bool) -> String {
    let t = diagram_theme_hex(dark);
    let css = format!(
        "<style>.node rect,.node polygon,.node circle,.node ellipse{{fill:{};stroke:{};stroke-width:1.1px;}}.node text{{fill:{};}}.cluster rect{{fill:{};stroke:{};stroke-width:1px;}}.edgePath,.flowchart-link{{stroke:{};stroke-width:1.1px;}}.edgeLabel text{{fill:{};}}.edgeLabel rect,.edgeLabelBg{{fill:{};stroke:{};stroke-width:1px;}}</style>",
        t.node_fill,
        t.node_border,
        t.text,
        t.cluster,
        t.node_border,
        t.edge,
        t.edge,
        t.edge_label_bg,
        t.node_border,
    );
    let Some(gt) = svg.find('>') else {
        return svg.to_owned();
    };
    let mut out = String::with_capacity(svg.len() + css.len());
    out.push_str(&svg[..=gt]);
    out.push_str(&css);
    out.push_str(&svg[gt + 1..]);
    hoist_edge_labels_above_nodes(&out)
}
