//! Mermaid source normalization (edge-label quote stripping), high-contrast theme SVG styling,
//! and readable minimum display-scale math for wide flowcharts (`S-21`).

use mermaid_rs_renderer::Graph;

use super::svg_safe::{MAX_DISPLAY_H, MAX_SVG_DIMENSION};
pub use super::svg_theme::{
    DIAGRAM_CANVAS_BG, DiagramThemeHex, diagram_theme_hex, hoist_edge_labels_above_nodes,
    inject_mermaid_theme_css,
};
use super::zoom_pan::{MAX_ZOOM, MIN_ZOOM};

pub const MAX_INLINE_RASTER_EDGE: f32 = 4096.0;
pub const MAX_INLINE_RASTER_PIXELS: f32 = 4_000_000.0;
pub const MAX_LIGHTBOX_RASTER_EDGE: f32 = 4096.0;
pub const MAX_LIGHTBOX_RASTER_PIXELS: f32 = 8_000_000.0;
pub const HOVER_GUTTER_H: f32 = 26.0;
const LIGHTBOX_BASE_MAX_W: f32 = 1400.0;
const LIGHTBOX_BASE_MAX_H: f32 = 900.0;

/// Viewport and zoom parameters for high-resolution lightbox diagram rasterization.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightboxRasterSpec {
    pub stage_w: f32,
    pub stage_h: f32,
    pub fit_mode: bool,
    pub zoom: f32,
    pub scale_factor: f32,
}

impl LightboxRasterSpec {
    pub fn default_fit(scale_factor: f32) -> Self {
        Self {
            stage_w: 1056.0,
            stage_h: 680.0,
            fit_mode: true,
            zoom: 1.0,
            scale_factor,
        }
    }
}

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

/// Clamps intrinsic diagram CSS dimensions to the Lightbox base envelope while strictly
/// preserving aspect ratio (`L1`).
pub fn clamp_lightbox_base(intrinsic_w: f32, intrinsic_h: f32) -> (f32, f32) {
    let (w, h) = (intrinsic_w.max(1.0), intrinsic_h.max(1.0));
    let scale = (LIGHTBOX_BASE_MAX_W / w)
        .min(LIGHTBOX_BASE_MAX_H / h)
        .min(1.0);
    ((w * scale).max(1.0), (h * scale).max(1.0))
}

/// Computes inline CSS display dimensions `(disp_w, disp_h)` at natural 1.0 scale (never
/// shrinking below 1.0 and never upscaling, matching ChatGPT diagrams) (`D1`).
pub fn compute_inline_display_size(intrinsic_w: f32, intrinsic_h: f32) -> (f32, f32) {
    (
        intrinsic_w.clamp(1.0, MAX_SVG_DIMENSION),
        intrinsic_h.clamp(1.0, MAX_SVG_DIMENSION),
    )
}

/// Returns the exact off-viewport placeholder height matching the live rendered body plus the
/// in-flow hover gutter (`26px`) so scrolling across the prefetch edge never jumps (`D1`/`L3`).
pub fn inline_placeholder_height(intrinsic_h: f32, max_display_h: f32, frameless: bool) -> f32 {
    if frameless {
        intrinsic_h.clamp(1.0, MAX_SVG_DIMENSION) + HOVER_GUTTER_H
    } else {
        let cap = max_display_h.clamp(200.0, MAX_DISPLAY_H);
        (intrinsic_h + 24.0).clamp(120.0, cap) + HOVER_GUTTER_H
    }
}

/// Computes inline raster pixel dimensions from the diagram's natural displayed CSS size
/// multiplied by the window scale factor (`D1`).
pub fn compute_inline_raster_size(
    intrinsic_w: f32,
    intrinsic_h: f32,
    scale_factor: f32,
) -> (i32, i32) {
    let (disp_w, disp_h) = compute_inline_display_size(intrinsic_w, intrinsic_h);
    let scale = scale_factor.clamp(1.0, 2.5);
    clamp_raster_pixels(
        (disp_w * scale).max(64.0),
        (disp_h * scale).max(48.0),
        MAX_INLINE_RASTER_EDGE,
        MAX_INLINE_RASTER_PIXELS,
    )
}

/// Computes high-resolution raster dimensions for the Expand Lightbox at its actual viewport
/// size, zoom step, and device scale so Fit and zoomed diagrams stay crisp without wasting pixels
/// on tall diagrams (`L1` / `L3`).
pub fn compute_lightbox_raster_size_for_view(
    intrinsic_w: f32,
    intrinsic_h: f32,
    spec: LightboxRasterSpec,
) -> (i32, i32) {
    let (w, h) = (intrinsic_w.max(1.0), intrinsic_h.max(1.0));
    let (sw, sh) = (spec.stage_w.max(240.0), spec.stage_h.max(160.0));
    let scale = spec.scale_factor.clamp(1.0, 3.0);
    let (target_css_w, target_css_h) = if spec.fit_mode {
        let fit_scale = (sw / w).min(sh / h).clamp(0.05, 2.5);
        (w * fit_scale, h * fit_scale)
    } else {
        let (base_w, base_h) = clamp_lightbox_base(w, h);
        let zoom = spec.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        (base_w * zoom, base_h * zoom)
    };
    clamp_raster_pixels(
        (target_css_w * scale).max(160.0),
        (target_css_h * scale).max(96.0),
        MAX_LIGHTBOX_RASTER_EDGE,
        MAX_LIGHTBOX_RASTER_PIXELS,
    )
}

/// Computes high-resolution raster dimensions for the Expand Lightbox zoom/pan view.
pub fn compute_lightbox_raster_size(
    intrinsic_w: f32,
    intrinsic_h: f32,
    scale_factor: f32,
) -> (i32, i32) {
    compute_lightbox_raster_size_for_view(
        intrinsic_w,
        intrinsic_h,
        LightboxRasterSpec::default_fit(scale_factor),
    )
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

/// Computes diagram display dimensions for a framed `DiagramCanvas` stage:
/// - In Fit mode, always fits inside `(avail_w, avail_h)` without overflowing (`L1` / `L3`).
/// - At explicit zoom (`!fit_mode`), uses true 1:1 intrinsic dimensions scaled by `zoom`.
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
        let display_width = (w * raw_fit).max(1.0);
        let display_height = (h * raw_fit).max(1.0);
        DiagramDisplayLayout {
            base_width: w,
            base_height: h,
            display_width,
            display_height,
            effective_scale: raw_fit,
            overflows_viewport: false,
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

/// Tightens `DiagramData::Graph` (flowchart/state/class/ER) canvas bounds around visible nodes,
/// visible subgraphs, routed edges, edge labels, and state notes (`L3`), removing empty vertical
/// and horizontal slack left by hidden anchor nodes or unshrunk layout bounds.
pub fn tighten_graph_layout_bounds(layout: &mut mermaid_rs_renderer::Layout) {
    let mermaid_rs_renderer::layout::DiagramData::Graph { state_notes } = &layout.diagram else {
        return;
    };
    const PAD: f32 = 12.0;
    const LABEL_PAD: f32 = 6.0;
    let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
    let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut include = |x0: f32, y0: f32, x1: f32, y1: f32| {
        if x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite() {
            min_x = min_x.min(x0);
            min_y = min_y.min(y0);
            max_x = max_x.max(x1);
            max_y = max_y.max(y1);
        }
    };
    for node in layout.nodes.values().filter(|n| !n.hidden) {
        include(node.x, node.y, node.x + node.width, node.y + node.height);
    }
    for sub in &layout.subgraphs {
        let invisible = sub.label.trim().is_empty()
            && sub.style.stroke.as_deref() == Some("none")
            && sub.style.fill.as_deref() == Some("none");
        if !invisible {
            include(sub.x, sub.y, sub.x + sub.width, sub.y + sub.height);
        }
    }
    for edge in &layout.edges {
        for &(px, py) in &edge.points {
            include(px, py, px, py);
        }
        for (lbl, anchor) in [
            (&edge.label, edge.label_anchor),
            (&edge.start_label, edge.start_label_anchor),
            (&edge.end_label, edge.end_label_anchor),
        ] {
            if let (Some(tb), Some((ax, ay))) = (lbl, anchor) {
                let hw = tb.width * 0.5 + LABEL_PAD;
                let hh = tb.height * 0.5 + LABEL_PAD;
                include(ax - hw, ay - hh, ax + hw, ay + hh);
            }
        }
    }
    for note in state_notes {
        include(note.x, note.y, note.x + note.width, note.y + note.height);
    }
    if !(min_x.is_finite() && min_y.is_finite() && max_x > min_x && max_y > min_y) {
        return;
    }
    let dx = PAD - min_x;
    let dy = PAD - min_y;
    if dx.abs() > 0.25 || dy.abs() > 0.25 {
        for node in layout.nodes.values_mut() {
            node.x += dx;
            node.y += dy;
        }
        for sub in &mut layout.subgraphs {
            sub.x += dx;
            sub.y += dy;
        }
        for edge in &mut layout.edges {
            for pt in &mut edge.points {
                pt.0 += dx;
                pt.1 += dy;
            }
            for anchor in [
                &mut edge.label_anchor,
                &mut edge.start_label_anchor,
                &mut edge.end_label_anchor,
            ]
            .into_iter()
            .flatten()
            {
                anchor.0 += dx;
                anchor.1 += dy;
            }
        }
        if let mermaid_rs_renderer::layout::DiagramData::Graph { state_notes } = &mut layout.diagram
        {
            for note in state_notes {
                note.x += dx;
                note.y += dy;
            }
        }
    }
    layout.width = (max_x - min_x + PAD * 2.0).max(1.0);
    layout.height = (max_y - min_y + PAD * 2.0).max(1.0);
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
