use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use gpui::{AppContext as _, AsyncApp, Image, ImageFormat, RenderImage, SvgRenderer};
use mermaid_rs_renderer::Layout;
use mermaid_rs_renderer::layout::DiagramData;

use super::finished::{DiagramId, render_diagram};
use super::hit_index::DiagramHitIndex;
use super::normalize::{
    MAX_INLINE_DISPLAY_EDGE, MAX_INLINE_RASTER_PIXELS, ViewportRasterPlan, ViewportRasterSpec,
    compute_inline_display_size, compute_inline_raster_size,
};
use super::svg_safe::{Rect, parse_svg_locked, render_image_byte_size, render_parsed_locked};
use super::svg_theme::diagram_theme_hex;
use super::text_extract::{DiagramTextOverlay, around, edge_labels, split_shapes_and_text_runs};
use super::text_overlay::should_use_native_text_overlay;
use super::viewport_raster::{resolve_parsed_tree, text_and_hit_bytes};
use super::{MermaidError, RenderedDiagram};

const VIEWPORT_CONTINUOUS_DEBOUNCE_MS: u64 = 90;

static QUEUED_RASTER_BUFFER_BYTES: AtomicUsize = AtomicUsize::new(0);

pub fn queued_raster_buffer_bytes() -> usize {
    QUEUED_RASTER_BUFFER_BYTES.load(Ordering::Acquire)
}

struct QueuedBufferGuard {
    bytes: usize,
}

impl QueuedBufferGuard {
    fn reserve(bytes: usize) -> Self {
        if bytes > 0 {
            QUEUED_RASTER_BUFFER_BYTES.fetch_add(bytes, Ordering::AcqRel);
        }
        Self { bytes }
    }
}

impl Drop for QueuedBufferGuard {
    fn drop(&mut self) {
        if self.bytes > 0 {
            QUEUED_RASTER_BUFFER_BYTES.fetch_sub(self.bytes, Ordering::AcqRel);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewportKey {
    pixels: (i32, i32),
    fit_mode: bool,
    zoom: u16,
    crop: (i16, i16),
}

impl ViewportKey {
    pub fn of(spec: ViewportRasterSpec, plan: ViewportRasterPlan) -> Self {
        let step = |from: f32, stage: f32| (from / (stage * 0.20).max(32.0)).round() as i16;
        Self {
            pixels: (plan.px_w, plan.px_h),
            fit_mode: spec.fit_mode,
            zoom: if spec.fit_mode {
                0
            } else {
                (spec.zoom * 100.0).round().clamp(1.0, 4000.0) as u16
            },
            crop: plan.crop.map_or((0, 0), |(x, y, ..)| {
                (step(x, spec.stage_w), step(y, spec.stage_h))
            }),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CachedDiagram {
    pub render_image: Arc<RenderImage>,
    pub width: f32,
    pub height: f32,
    pub byte_size: usize,
    pub kind: &'static str,
    pub crop: Option<Rect>,
    pub text_overlay: Option<Arc<DiagramTextOverlay>>,
    pub hit_index: Option<Arc<DiagramHitIndex>>,
}

impl CachedDiagram {
    fn new(
        render_image: Arc<RenderImage>,
        drawn: &RenderedDiagram,
        crop: Option<Rect>,
        text_overlay: Option<Arc<DiagramTextOverlay>>,
    ) -> Self {
        let hit_index = drawn.hit_index.clone();
        Self {
            byte_size: render_image_byte_size(&render_image)
                + text_and_hit_bytes(text_overlay.as_deref(), hit_index.as_deref()),
            render_image,
            width: drawn.width,
            height: drawn.height,
            kind: drawn.kind,
            crop,
            text_overlay,
            hit_index,
        }
    }
}

pub fn rasterize_diagram_for_viewport_cancellable(
    src: &str,
    raw: bool,
    dark: bool,
    spec: ViewportRasterSpec,
    renderer: &SvgRenderer,
    is_current: &(impl Fn() -> bool + Sync),
) -> Result<Option<CachedDiagram>, MermaidError> {
    if !is_current() {
        return Ok(None);
    }
    let (tree, plan, drawn, text_overlay) = resolve_parsed_tree(src, raw, dark, spec, renderer)?;
    if !is_current() {
        return Ok(None);
    }
    let size = (plan.px_w, plan.px_h);
    let base_pixels = usize::try_from(size.0)
        .ok()
        .zip(usize::try_from(size.1).ok())
        .and_then(|(w, h)| w.checked_mul(h)?.checked_mul(4))
        .unwrap_or(0);
    let scratch_bytes = if plan.supersample_2x {
        base_pixels.saturating_mul(5)
    } else {
        base_pixels
    };
    let _guard = QueuedBufferGuard::reserve(scratch_bytes);
    let smoothed = if plan.supersample_2x {
        let twice = render_parsed_locked(&tree, (size.0 * 2, size.1 * 2), renderer)
            .map_err(MermaidError::Raster)?;
        if !is_current() {
            return Ok(None);
        }
        let down = twice
            .as_bytes(0)
            .and_then(|bgra| downsample_bgra_2x(bgra, size.0 as usize, size.1 as usize));
        if !is_current() {
            return Ok(None);
        }
        down.and_then(|bgra| bgra_to_render_image(size, &bgra, renderer.clone()))
    } else {
        None
    };
    if !is_current() {
        return Ok(None);
    }
    let image = match smoothed {
        Some(image) => image,
        None => render_parsed_locked(&tree, size, renderer).map_err(MermaidError::Raster)?,
    };
    if !is_current() {
        return Ok(None);
    }
    Ok(Some(CachedDiagram::new(
        image,
        &drawn,
        plan.crop,
        text_overlay,
    )))
}

pub fn rasterize_diagram_for_viewport(
    src: &str,
    raw: bool,
    dark: bool,
    spec: ViewportRasterSpec,
    renderer: &SvgRenderer,
) -> Result<CachedDiagram, MermaidError> {
    rasterize_diagram_for_viewport_cancellable(src, raw, dark, spec, renderer, &|| true)?
        .ok_or_else(|| MermaidError::Raster("diagram raster cancelled".to_owned()))
}

pub struct ViewportDrawing {
    pub source: String,
    pub id: DiagramId,
    pub spec: ViewportRasterSpec,
    pub waits: bool,
    pub generation: u64,
    pub live_generation: Arc<AtomicU64>,
}

impl ViewportDrawing {
    pub(super) fn is_current(&self) -> bool {
        self.live_generation.load(Ordering::Acquire) == self.generation
    }

    pub async fn draw(self, cx: &mut AsyncApp) -> Option<CachedDiagram> {
        if self.waits {
            let wait = Duration::from_millis(VIEWPORT_CONTINUOUS_DEBOUNCE_MS);
            cx.background_executor().timer(wait).await;
        }
        if !self.is_current() {
            return None;
        }
        let renderer = cx.update(|cx| cx.svg_renderer());
        let (drawing, drawn) = cx
            .background_spawn(async move {
                let (raw, dark, spec) = (self.id.raw, self.id.dark, self.spec);
                let drawn = rasterize_diagram_for_viewport_cancellable(
                    &self.source,
                    raw,
                    dark,
                    spec,
                    &renderer,
                    &|| self.is_current(),
                )
                .inspect_err(|err| tracing::debug!(error = %err, "diagram raster failed"))
                .ok()
                .flatten();
                (self, drawn)
            })
            .await;
        drawn.filter(|_| drawing.is_current())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DiagramRasterSpec {
    pub scale_factor: f32,
}

pub fn rasterize_diagram_for_inline(
    src: &str,
    raw: bool,
    dark: bool,
    spec: DiagramRasterSpec,
    renderer: &SvgRenderer,
) -> Result<CachedDiagram, MermaidError> {
    let drawn = render_diagram(src, raw, dark)?;
    let shown_scale = compute_inline_display_size(drawn.width, drawn.height).0 / drawn.width;
    let split = should_use_native_text_overlay(raw, shown_scale, 1)
        .then(|| {
            let color = diagram_theme_hex(dark).text;
            split_shapes_and_text_runs(&drawn.svg, &drawn.text_boxes, &color)
        })
        .flatten();
    let shapes = split.as_ref().map_or(&drawn.svg, |(shapes, _)| shapes);
    let image = draw_inline_size(shapes, &drawn, spec.scale_factor, renderer)?;
    let text_overlay = split.map(|(_, text)| Arc::new(text));
    Ok(CachedDiagram::new(image, &drawn, None, text_overlay))
}

pub fn rasterize_diagram_for_export(
    src: &str,
    raw: bool,
    dark: bool,
    scale_factor: f32,
    renderer: &SvgRenderer,
) -> Result<Arc<RenderImage>, MermaidError> {
    let drawn = render_diagram(src, raw, dark)?;
    draw_inline_size(&drawn.svg, &drawn, scale_factor, renderer)
}

fn draw_inline_size(
    svg: &[u8],
    drawn: &RenderedDiagram,
    scale_factor: f32,
    renderer: &SvgRenderer,
) -> Result<Arc<RenderImage>, MermaidError> {
    let size = compute_inline_raster_size(drawn.width, drawn.height, scale_factor);
    let tree = parse_svg_locked(svg, renderer).map_err(MermaidError::Raster)?;
    let (twice_w, twice_h) = (size.0 as f32 * 2.0, size.1 as f32 * 2.0);
    if twice_w.max(twice_h) <= MAX_INLINE_DISPLAY_EDGE
        && twice_w * twice_h <= MAX_INLINE_RASTER_PIXELS
        && let Ok(twice) = render_parsed_locked(&tree, (size.0 * 2, size.1 * 2), renderer)
        && let Some(bgra) = twice
            .as_bytes(0)
            .and_then(|bgra| downsample_bgra_2x(bgra, size.0 as usize, size.1 as usize))
        && let Some(image) = bgra_to_render_image(size, &bgra, renderer.clone())
    {
        return Ok(image);
    }
    render_parsed_locked(&tree, size, renderer).map_err(MermaidError::Raster)
}

fn downsample_bgra_2x(src: &[u8], dst_w: usize, dst_h: usize) -> Option<Vec<u8>> {
    if dst_w == 0 || dst_h == 0 || src.len() != dst_w * dst_h * 16 {
        return None;
    }
    let mut out = Vec::with_capacity(dst_w * dst_h * 4);
    for rows in src.chunks_exact(dst_w * 16) {
        let (top, bottom) = rows.split_at(dst_w * 8);
        for (top, bottom) in top.chunks_exact(8).zip(bottom.chunks_exact(8)) {
            let (mut sum, mut alpha) = ([0u32; 3], 0u32);
            for pixel in top.chunks_exact(4).chain(bottom.chunks_exact(4)) {
                let weight = u32::from(pixel[3]);
                alpha += weight;
                for (total, channel) in sum.iter_mut().zip(pixel) {
                    *total += u32::from(*channel) * weight;
                }
            }
            let straight = |total: u32| ((total + alpha / 2) / alpha.max(1)) as u8;
            out.extend(sum.map(straight));
            out.push(((alpha + 2) / 4) as u8);
        }
    }
    Some(out)
}

fn bgra_to_render_image(
    (width, height): (i32, i32),
    bgra: &[u8],
    renderer: SvgRenderer,
) -> Option<Arc<RenderImage>> {
    const HEADER: u32 = 70;
    let pixel_bytes = u32::try_from(bgra.len()).ok()?;
    let mut bmp = vec![0u8; HEADER as usize];
    bmp[0..2].copy_from_slice(b"BM");
    bmp[26..30].copy_from_slice(&[1, 0, 32, 0]);
    for (at, value) in [
        (2, HEADER.checked_add(pixel_bytes)?),
        (10, HEADER),
        (14, 56),
        (18, width as u32),
        (22, -height as u32),
        (30, 3),
        (34, pixel_bytes),
        (54, 0x00FF_0000),
        (58, 0x0000_FF00),
        (62, 0x0000_00FF),
        (66, 0xFF00_0000),
    ] {
        bmp[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    bmp.extend_from_slice(bgra);
    Image::from_bytes(ImageFormat::Bmp, bmp)
        .to_image_data(renderer)
        .ok()
}

pub(super) fn tighten_graph_layout_bounds(layout: &mut Layout) {
    const PAD: f32 = 12.0;
    let DiagramData::Graph { state_notes } = &layout.diagram else {
        return;
    };
    let is_none = |paint: &Option<String>| paint.as_deref() == Some("none");
    let nodes = layout.nodes.values().filter(|node| !node.hidden);
    let subgraphs = layout.subgraphs.iter().filter(|sub| {
        !(sub.label.trim().is_empty() && is_none(&sub.style.stroke) && is_none(&sub.style.fill))
    });
    let points = layout.edges.iter().flat_map(|edge| &edge.points);
    let labels = layout.edges.iter().flat_map(edge_labels);
    let bounds = (nodes.map(|n| (n.x, n.y, n.width, n.height)))
        .chain(subgraphs.map(|s| (s.x, s.y, s.width, s.height)))
        .chain(points.map(|&(x, y)| (x, y, 0.0, 0.0)))
        .chain(labels.map(|(label, at)| around(at, label.width + PAD, label.height + PAD)))
        .chain(state_notes.iter().map(|n| (n.x, n.y, n.width, n.height)))
        .map(|(x, y, w, h)| [x, y, x + w, y + h])
        .filter(|edges| edges.iter().all(|edge| edge.is_finite()))
        .reduce(|a, b| {
            let (left, top) = (a[0].min(b[0]), a[1].min(b[1]));
            [left, top, a[2].max(b[2]), a[3].max(b[3])]
        });
    let Some([left, top, right, bottom]) = bounds.filter(|b| b[2] > b[0] && b[3] > b[1]) else {
        return;
    };
    let (dx, dy) = (PAD - left, PAD - top);
    if dx.abs() > 0.25 || dy.abs() > 0.25 {
        let shift = |x: &mut f32, y: &mut f32| {
            *x += dx;
            *y += dy;
        };
        for node in layout.nodes.values_mut() {
            shift(&mut node.x, &mut node.y);
        }
        for sub in &mut layout.subgraphs {
            shift(&mut sub.x, &mut sub.y);
        }
        for edge in &mut layout.edges {
            let anchors = [
                &mut edge.label_anchor,
                &mut edge.start_label_anchor,
                &mut edge.end_label_anchor,
            ];
            let points = edge.points.iter_mut();
            for (x, y) in points.chain(anchors.into_iter().flatten()) {
                shift(x, y);
            }
        }
        if let DiagramData::Graph { state_notes } = &mut layout.diagram {
            for note in state_notes {
                shift(&mut note.x, &mut note.y);
            }
        }
    }
    layout.width = (right - left + PAD * 2.0).max(1.0);
    layout.height = (bottom - top + PAD * 2.0).max(1.0);
}
