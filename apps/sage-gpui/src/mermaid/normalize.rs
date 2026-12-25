use mermaid_rs_renderer::Graph;

use super::svg_safe::Rect;
use super::zoom_pan::{MAX_ZOOM, MIN_ZOOM};

pub(super) const MAX_INLINE_DISPLAY_EDGE: f32 = 4096.0;
const MAX_INLINE_RASTER_PIXELS: f32 = 4_000_000.0;
const MAX_LIGHTBOX_RASTER_EDGE: f32 = 4096.0;
pub const MAX_LIGHTBOX_RASTER_PIXELS: f32 = 8_000_000.0;
const SUPERSAMPLE_SCALE_THRESHOLD: f32 = 0.85;
pub const BOLD_SMALL_TEXT_SCALE_THRESHOLD: f32 = 0.75;
pub const DIAGRAM_NATURAL_FONT_PX: f32 = 14.0;
const MIN_READABLE_FONT_PX: f32 = 12.0;
pub(super) const STAGE_PAD_PX: f32 = 12.0;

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

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightboxOpenView {
    pub fit_mode: bool,
    pub pan_x: f32,
    pub pan_y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportRasterPlan {
    pub px_w: i32,
    pub px_h: i32,
    pub display_w: f32,
    pub display_h: f32,
    pub shown_scale: f32,
    pub supersample_2x: bool,
    pub bold_small_text: bool,
    pub crop: Option<Rect>,
}

fn stage_room(stage_w: f32, stage_h: f32) -> (f32, f32) {
    let pad = STAGE_PAD_PX * 2.0;
    ((stage_w - pad).max(160.0), (stage_h - pad).max(96.0))
}

fn fitted_scale((w, h): (f32, f32), (room_w, room_h): (f32, f32)) -> f32 {
    (room_w / w).min(room_h / h).min(1.0)
}

fn at_least_one(w: f32, h: f32) -> (f32, f32) {
    (w.max(1.0), h.max(1.0))
}

pub fn compute_lightbox_open_view(w: f32, h: f32, stage_w: f32, stage_h: f32) -> LightboxOpenView {
    let (size, room) = (at_least_one(w, h), stage_room(stage_w, stage_h));
    let fit_mode = fitted_scale(size, room) * DIAGRAM_NATURAL_FONT_PX >= MIN_READABLE_FONT_PX;
    let corner = |side: f32, room: f32| {
        if fit_mode {
            0.0
        } else {
            (side - room).max(0.0) * 0.5
        }
    };
    LightboxOpenView {
        fit_mode,
        pan_x: corner(size.0, room.0),
        pan_y: corner(size.1, room.1),
    }
}

fn clamp_raster_pixels((w, h): (f32, f32), max_edge: f32, max_pixels: f32) -> (i32, i32) {
    let fit = (max_edge / w.max(h)).min(1.0);
    let (w, h) = (w * fit, h * fit);
    let thin = (max_pixels / (w * h)).min(1.0).sqrt();
    let side = |pixels: f32| (pixels * thin).round().clamp(1.0, max_edge) as i32;
    (side(w), side(h))
}

pub(super) fn compute_inline_display_size(w: f32, h: f32) -> (f32, f32) {
    let (w, h) = at_least_one(w, h);
    let shrink = (MAX_INLINE_DISPLAY_EDGE / w.max(h)).min(1.0);
    at_least_one(w * shrink, h * shrink)
}

pub(super) fn compute_inline_raster_size(w: f32, h: f32, scale_factor: f32) -> (i32, i32) {
    let (w, h) = compute_inline_display_size(w, h);
    let scale = scale_factor.clamp(1.0, 2.5);
    let pixels = ((w * scale).max(64.0), (h * scale).max(48.0));
    clamp_raster_pixels(pixels, MAX_INLINE_DISPLAY_EDGE, MAX_INLINE_RASTER_PIXELS)
}

fn can_draw_twice_as_big(shown_scale: f32, px_w: i32, px_h: i32) -> bool {
    let (w, h) = (px_w as f32 * 2.0, px_h as f32 * 2.0);
    shown_scale < SUPERSAMPLE_SCALE_THRESHOLD
        && w.max(h) <= MAX_LIGHTBOX_RASTER_EDGE
        && w * h <= MAX_LIGHTBOX_RASTER_PIXELS
}

pub fn compute_viewport_raster_plan(
    w: f32,
    h: f32,
    spec: ViewportRasterSpec,
) -> ViewportRasterPlan {
    let (w, h) = at_least_one(w, h);
    let (stage_w, stage_h) = (spec.stage_w.max(184.0), spec.stage_h.max(120.0));
    let shown_scale = if spec.fit_mode {
        fitted_scale((w, h), stage_room(stage_w, stage_h))
    } else {
        spec.zoom.clamp(MIN_ZOOM, MAX_ZOOM)
    };
    let scale = spec.scale_factor.clamp(1.0, 3.0);
    let (display_w, display_h) = at_least_one(w * shown_scale, h * shown_scale);
    let full = |side: f32| (side * scale).round().max(1.0);
    let (full_w, full_h) = (full(display_w), full(display_h));
    let plan = |px_w, px_h, (display_w, display_h), crop| ViewportRasterPlan {
        px_w,
        px_h,
        display_w,
        display_h,
        shown_scale,
        supersample_2x: can_draw_twice_as_big(shown_scale, px_w, px_h),
        bold_small_text: shown_scale < BOLD_SMALL_TEXT_SCALE_THRESHOLD,
        crop,
    };
    if full_w.max(full_h) <= MAX_LIGHTBOX_RASTER_EDGE
        && full_w * full_h <= MAX_LIGHTBOX_RASTER_PIXELS
    {
        let display = (full_w / scale, full_h / scale);
        return plan(full_w as i32, full_h as i32, display, None);
    }
    let visible = |stage: f32, display: f32, pan: f32, side: f32| {
        let origin = (stage - display) * 0.5 + if spec.fit_mode { 0.0 } else { pan };
        let margin = stage * 0.25;
        let from = ((-margin - origin) / shown_scale).clamp(0.0, side - 1.0);
        let to = (stage + margin - origin) / shown_scale;
        (
            from,
            (to.clamp((from + 1.0).min(side), side) - from).max(1.0),
        )
    };
    let (x, crop_w) = visible(stage_w, display_w, spec.pan_x, w);
    let (y, crop_h) = visible(stage_h, display_h, spec.pan_y, h);
    let pixels = |side: f32| (side * shown_scale * scale).round().max(1.0);
    let (px_w, px_h) = clamp_raster_pixels(
        (pixels(crop_w), pixels(crop_h)),
        MAX_LIGHTBOX_RASTER_EDGE,
        MAX_LIGHTBOX_RASTER_PIXELS,
    );
    let crop = Some((x, y, crop_w, crop_h));
    plan(px_w, px_h, (display_w, display_h), crop)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiagramDisplayLayout {
    pub base_width: f32,
    pub base_height: f32,
    pub display_width: f32,
    pub display_height: f32,
    pub effective_scale: f32,
}

pub fn compute_diagram_display_layout(
    w: f32,
    h: f32,
    stage: (f32, f32),
    fit_mode: bool,
    zoom: f32,
) -> DiagramDisplayLayout {
    let (w, h) = at_least_one(w, h);
    let effective_scale = if fit_mode {
        fitted_scale((w, h), stage_room(stage.0, stage.1))
    } else {
        zoom.clamp(MIN_ZOOM, MAX_ZOOM)
    };
    let (display_width, display_height) = at_least_one(w * effective_scale, h * effective_scale);
    DiagramDisplayLayout {
        base_width: w,
        base_height: h,
        display_width,
        display_height,
        effective_scale,
    }
}

pub(super) fn strip_edge_label_quotes(raw: &str) -> &str {
    let mut label = raw.trim();
    let unquoted = |label: &str| {
        let inner = |quote| label.strip_prefix(quote)?.strip_suffix(quote).map(str::len);
        inner('"').or_else(|| inner('\''))
    };
    while let Some(len) = unquoted(label) {
        label = label[1..1 + len].trim();
    }
    if label.matches('"').count() == 1 {
        label = label.trim_matches('"').trim();
    }
    label
}

pub(super) fn normalize_flowchart(source: &str) -> String {
    let lines = source.split('\n').map(|line| {
        let start = line.trim_start();
        if start.starts_with("%%") || start.starts_with("click ") {
            line.to_owned()
        } else {
            normalize_flowchart_line(line)
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

fn normalize_flowchart_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let (mut depth, mut quote) = (0usize, None);
    let mut rest = line;
    while let Some(ch) = rest.chars().next() {
        rest = &rest[ch.len_utf8()..];
        match (ch, quote) {
            (_, Some(open)) if open == ch => quote = None,
            (_, Some(_)) => {}
            ('"' | '\'', None) if depth > 0 => quote = Some(ch),
            ('[' | '(' | '{', None) => depth += 1,
            (']' | ')' | '}', None) => depth = depth.saturating_sub(1),
            ('|', None) if depth == 0 && ends_with_arrow(&out) => {
                if let Some((label, after)) = rest.split_once('|') {
                    out.truncate(out.trim_end_matches([' ', '\t']).len());
                    out.extend(["|", strip_edge_label_quotes(label), "|"]);
                    rest = after;
                    continue;
                }
            }
            _ => {}
        }
        out.push(ch);
    }
    out
}

fn ends_with_arrow(prefix: &str) -> bool {
    let prefix = prefix.trim_end();
    let ends_node = |c: char| c.is_ascii_whitespace() || matches!(c, ']' | ')' | '}' | ';');
    let arrow = prefix.rsplit(ends_node).next().unwrap_or(prefix);
    arrow.ends_with(['>', '-', '=', '.', 'o', 'x'])
        && ["--", "==", "..", "->"]
            .iter()
            .any(|part| arrow.contains(part))
}

pub(super) fn normalize_parsed_graph(graph: &mut Graph) {
    for edge in &mut graph.edges {
        for label in [&mut edge.label, &mut edge.start_label, &mut edge.end_label] {
            *label = label
                .as_deref()
                .map(|label| strip_edge_label_quotes(label).to_owned())
                .filter(|label| !label.is_empty());
        }
    }
}
