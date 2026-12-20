//! Mermaid source normalization (edge-label quote stripping), high-contrast theme SVG styling,
//! and readable minimum display-scale math for wide flowcharts (`S-21`).

use std::sync::atomic::{AtomicUsize, Ordering};

use mermaid_rs_renderer::Graph;

use super::svg_safe::MAX_DISPLAY_H;
pub use super::svg_safe::MAX_SVG_DIMENSION;
pub use super::svg_theme::{
    BOLD_SMALL_TEXT_SCALE_THRESHOLD, DIAGRAM_CANVAS_BG, DiagramThemeHex, diagram_theme_hex,
    inject_mermaid_theme_css,
};
use super::zoom_pan::{MAX_ZOOM, MIN_ZOOM};

pub const MAX_CACHE_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_INLINE_RASTER_EDGE: f32 = 4096.0;
pub const MAX_INLINE_DISPLAY_EDGE: f32 = MAX_INLINE_RASTER_EDGE;
pub const MAX_INLINE_RASTER_PIXELS: f32 = 4_000_000.0;
pub const MAX_LIGHTBOX_RASTER_EDGE: f32 = 4096.0;
pub const MAX_LIGHTBOX_RASTER_PIXELS: f32 = 8_000_000.0;
pub const SUPERSAMPLE_SCALE_THRESHOLD: f32 = 0.85;
pub const HOVER_GUTTER_H: f32 = 26.0;
pub const DIAGRAM_NATURAL_FONT_PX: f32 = 14.0;
pub const MIN_READABLE_FONT_PX: f32 = 12.0;
const VIEWPORT_STAGE_PAD_PX: f32 = 12.0;

static SHARED_VIEWPORT_POOL_BYTES: AtomicUsize = AtomicUsize::new(0);

pub(super) fn shared_viewport_pool_bytes() -> usize {
    SHARED_VIEWPORT_POOL_BYTES.load(Ordering::Acquire)
}

pub(super) fn set_shared_viewport_pool_bytes(bytes: usize) {
    SHARED_VIEWPORT_POOL_BYTES.store(bytes, Ordering::Release);
}

/// Viewport, zoom, and pan parameters for exact-DPI diagram rasterization across both
/// framed Artifact Pane (`!frameless`) and Expand Lightbox (`DIAGRAM-FIT-1`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportRasterSpec {
    pub stage_w: f32,
    pub stage_h: f32,
    pub fit_mode: bool,
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
    pub scale_factor: f32,
}

impl ViewportRasterSpec {
    pub fn default_fit(scale_factor: f32) -> Self {
        Self {
            stage_w: 1056.0,
            stage_h: 680.0,
            fit_mode: true,
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            scale_factor,
        }
    }
}

/// Initial open viewport for a diagram in the Expand Lightbox (`O1`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightboxOpenView {
    pub fit_mode: bool,
    pub zoom: f32,
    pub effective_scale: f32,
    pub pan_x: f32,
    pub pan_y: f32,
}

/// Computed exact device-pixel raster target, snapped CSS display box, supersample/weight flags,
/// and optional visible-region SVG crop (`x, y, w, h`) when zoomed past raster caps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportRasterPlan {
    pub px_w: i32,
    pub px_h: i32,
    pub display_w: f32,
    pub display_h: f32,
    pub shown_scale: f32,
    pub supersample_2x: bool,
    pub bold_small_text: bool,
    pub crop: Option<(f32, f32, f32, f32)>,
}

/// Computes the initial Lightbox open state (`O1(b)`):
/// - Picks the larger of Fit (never upscaling past 100%) and the smallest readable scale keeping
///   Mermaid's 14px text at least 12px on screen (100% natural size).
/// - When readable scale exceeds Fit, opens at 100% scrolled to the top-left.
pub fn compute_lightbox_open_view(
    intrinsic_w: f32,
    intrinsic_h: f32,
    stage_w: f32,
    stage_h: f32,
) -> LightboxOpenView {
    let (w, h) = (intrinsic_w.max(1.0), intrinsic_h.max(1.0));
    let avail_w = (stage_w - VIEWPORT_STAGE_PAD_PX * 2.0).max(160.0);
    let avail_h = (stage_h - VIEWPORT_STAGE_PAD_PX * 2.0).max(120.0);
    let fit_scale = (avail_w / w).min(avail_h / h).min(1.0);
    if fit_scale * DIAGRAM_NATURAL_FONT_PX >= MIN_READABLE_FONT_PX {
        LightboxOpenView {
            fit_mode: true,
            zoom: 1.0,
            effective_scale: fit_scale,
            pan_x: 0.0,
            pan_y: 0.0,
        }
    } else {
        let pan_x = if w > avail_w {
            (w - avail_w) * 0.5
        } else {
            0.0
        };
        let pan_y = if h > avail_h {
            (h - avail_h) * 0.5
        } else {
            0.0
        };
        LightboxOpenView {
            fit_mode: false,
            zoom: 1.0,
            effective_scale: 1.0,
            pan_x,
            pan_y,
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

/// Computes inline CSS display dimensions `(disp_w, disp_h)` at natural 1.0 scale while
/// clamping proportionally to `MAX_INLINE_DISPLAY_EDGE` (4096 px) so uncropped inline rasters
/// never upscale past 1:1 or inflate chat height (`F2`).
pub fn compute_inline_display_size(intrinsic_w: f32, intrinsic_h: f32) -> (f32, f32) {
    let (w, h) = (intrinsic_w.max(1.0), intrinsic_h.max(1.0));
    let max_side = w.max(h);
    if max_side > MAX_INLINE_DISPLAY_EDGE {
        let s = MAX_INLINE_DISPLAY_EDGE / max_side;
        ((w * s).max(1.0), (h * s).max(1.0))
    } else {
        (w, h)
    }
}

/// Returns the exact off-viewport placeholder height matching the live rendered body plus the
/// in-flow hover gutter (`26px`) so scrolling across the prefetch edge never jumps (`D1`/`L3`).
pub fn inline_placeholder_height(intrinsic_h: f32, max_display_h: f32, frameless: bool) -> f32 {
    if frameless {
        intrinsic_h.clamp(1.0, MAX_INLINE_DISPLAY_EDGE) + HOVER_GUTTER_H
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

fn supersample_2x_eligible(shown_scale: f32, px_w: i32, px_h: i32) -> bool {
    let (w2, h2) = (px_w.max(0) as u64 * 2, px_h.max(0) as u64 * 2);
    shown_scale < SUPERSAMPLE_SCALE_THRESHOLD
        && px_w > 0
        && px_h > 0
        && w2 <= MAX_LIGHTBOX_RASTER_EDGE as u64
        && h2 <= MAX_LIGHTBOX_RASTER_EDGE as u64
        && w2.saturating_mul(h2) <= MAX_LIGHTBOX_RASTER_PIXELS as u64
}

/// Computes the exact 1:1 device-pixel raster plan for a viewport stage (Artifact Pane or
/// Lightbox) at its shown scale × window scale factor. Within pixel caps, locks target device
/// pixels to `(display * scale).round().max(1)` and returns snapped CSS display dims
/// `(px_w / scale, px_h / scale)`; past caps, crops to the visible region plus a 25% margin.
pub fn compute_viewport_raster_plan(
    intrinsic_w: f32,
    intrinsic_h: f32,
    spec: ViewportRasterSpec,
) -> ViewportRasterPlan {
    let (w, h) = (intrinsic_w.max(1.0), intrinsic_h.max(1.0));
    let (sw, sh) = (spec.stage_w.max(184.0), spec.stage_h.max(120.0));
    let avail_w = (sw - VIEWPORT_STAGE_PAD_PX * 2.0).max(160.0);
    let avail_h = (sh - VIEWPORT_STAGE_PAD_PX * 2.0).max(96.0);
    let scale = spec.scale_factor.clamp(1.0, 3.0);
    let shown_scale = if spec.fit_mode {
        (avail_w / w).min(avail_h / h).min(1.0)
    } else {
        spec.zoom.clamp(MIN_ZOOM, MAX_ZOOM)
    };
    let disp_w = (w * shown_scale).max(1.0);
    let disp_h = (h * shown_scale).max(1.0);
    let full_w = (disp_w * scale).round().max(1.0);
    let full_h = (disp_h * scale).round().max(1.0);
    let bold_small_text = shown_scale < BOLD_SMALL_TEXT_SCALE_THRESHOLD;
    if full_w <= MAX_LIGHTBOX_RASTER_EDGE
        && full_h <= MAX_LIGHTBOX_RASTER_EDGE
        && full_w * full_h <= MAX_LIGHTBOX_RASTER_PIXELS
    {
        let px_w = full_w.clamp(1.0, MAX_LIGHTBOX_RASTER_EDGE) as i32;
        let px_h = full_h.clamp(1.0, MAX_LIGHTBOX_RASTER_EDGE) as i32;
        return ViewportRasterPlan {
            px_w,
            px_h,
            display_w: px_w as f32 / scale,
            display_h: px_h as f32 / scale,
            shown_scale,
            supersample_2x: supersample_2x_eligible(shown_scale, px_w, px_h),
            bold_small_text,
            crop: None,
        };
    }
    let ox = (sw - disp_w) * 0.5 + if spec.fit_mode { 0.0 } else { spec.pan_x };
    let oy = (sh - disp_h) * 0.5 + if spec.fit_mode { 0.0 } else { spec.pan_y };
    let (mx, my) = (sw * 0.25, sh * 0.25);
    let x0 = ((-mx - ox) / shown_scale).clamp(0.0, (w - 1.0).max(0.0));
    let y0 = ((-my - oy) / shown_scale).clamp(0.0, (h - 1.0).max(0.0));
    let x1 = ((sw + mx - ox) / shown_scale).clamp((x0 + 1.0).min(w), w);
    let y1 = ((sh + my - oy) / shown_scale).clamp((y0 + 1.0).min(h), h);
    let (cw, ch) = ((x1 - x0).max(1.0), (y1 - y0).max(1.0));
    let (px_w, px_h) = clamp_raster_pixels(
        (cw * shown_scale * scale).round().max(1.0),
        (ch * shown_scale * scale).round().max(1.0),
        MAX_LIGHTBOX_RASTER_EDGE,
        MAX_LIGHTBOX_RASTER_PIXELS,
    );
    ViewportRasterPlan {
        px_w,
        px_h,
        display_w: disp_w,
        display_h: disp_h,
        shown_scale,
        supersample_2x: supersample_2x_eligible(shown_scale, px_w, px_h),
        bold_small_text,
        crop: Some((x0, y0, cw, ch)),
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
    let effective_scale = if fit_mode {
        (aw / w).min(ah / h).min(1.0)
    } else {
        zoom.clamp(MIN_ZOOM, MAX_ZOOM)
    };
    let (display_width, display_height) = (
        (w * effective_scale).max(1.0),
        (h * effective_scale).max(1.0),
    );
    DiagramDisplayLayout {
        base_width: w,
        base_height: h,
        display_width,
        display_height,
        effective_scale,
        overflows_viewport: !fit_mode && (display_width > aw + 1.0 || display_height > ah + 1.0),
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
