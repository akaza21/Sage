//! Pure Mermaid & SVG rasterization entry points for inline display and fullscreen Lightbox (`W6`).

use std::sync::Arc;

use gpui::{Image, ImageFormat, RenderImage, SvgRenderer};

use super::hit_index::DiagramHitIndex;
use super::normalize::{
    ViewportRasterPlan, ViewportRasterSpec, compute_inline_display_size, compute_inline_raster_size,
};
use super::svg_safe::{
    find_svg_open_tag, parse_svg_dimensions, rasterize_svg_at_size, render_image_byte_size,
    render_parsed_locked,
};
use super::svg_theme::diagram_theme_hex;
use super::text_extract::{DiagramTextOverlay, split_shapes_and_text_runs};
use super::text_overlay::should_use_native_text_overlay;
pub use super::viewport_raster::CachedDiagram;
use super::viewport_raster::{ResolvedParsedTree, content_hash, resolve_parsed_tree};
use super::{MAX_INPUT_BYTES, render_mermaid, render_mermaid_svg, render_svg_diagram};
use crate::state::LightboxHiResKey;

pub const VIEWPORT_CONTINUOUS_DEBOUNCE_MS: u64 = 90;
pub type ViewportStageKey = (u64, usize, bool, bool, u32, u16, u16, bool, u16, i16, i16);

pub const fn viewport_raster_debounce_ms(has_cached: bool, discrete_click: bool) -> u64 {
    if !has_cached || discrete_click {
        0
    } else {
        VIEWPORT_CONTINUOUS_DEBOUNCE_MS
    }
}

pub fn viewport_zoom_key(spec: ViewportRasterSpec) -> u16 {
    if spec.fit_mode {
        0
    } else {
        (spec.zoom * 100.0).round().clamp(1.0, 4000.0) as u16
    }
}

pub fn viewport_crop_bucket(spec: ViewportRasterSpec, plan: ViewportRasterPlan) -> (i16, i16) {
    if let Some((cx0, cy0, _, _)) = plan.crop {
        (
            (cx0 / (spec.stage_w * 0.20).max(32.0)).round() as i16,
            (cy0 / (spec.stage_h * 0.20).max(32.0)).round() as i16,
        )
    } else {
        (0, 0)
    }
}

pub fn make_viewport_stage_key(
    src: &str,
    raw: bool,
    dark: bool,
    theme_fp: u32,
    spec: ViewportRasterSpec,
    plan: ViewportRasterPlan,
) -> ViewportStageKey {
    let (cbx, cby) = viewport_crop_bucket(spec, plan);
    (
        content_hash(src),
        src.len(),
        !raw && dark,
        raw,
        theme_fp,
        plan.px_w.clamp(1, u16::MAX as i32) as u16,
        plan.px_h.clamp(1, u16::MAX as i32) as u16,
        spec.fit_mode,
        viewport_zoom_key(spec),
        cbx,
        cby,
    )
}

/// Shared exact-pixel Lightbox hi-res key (zero 64 px Fit bucket quantization, `F9`).
pub fn make_lightbox_hi_res_key(
    index: usize,
    src: &str,
    dark: bool,
    theme_fp: u32,
    spec: ViewportRasterSpec,
    plan: ViewportRasterPlan,
) -> LightboxHiResKey {
    let (cbx, cby) = viewport_crop_bucket(spec, plan);
    (
        index,
        src.to_owned(),
        dark,
        theme_fp,
        plan.px_w.clamp(1, u16::MAX as i32) as u16,
        plan.px_h.clamp(1, u16::MAX as i32) as u16,
        spec.fit_mode,
        viewport_zoom_key(spec),
        cbx,
        cby,
    )
}

/// Unified exact-DPI diagram rasterizer for both framed Artifact Pane and Lightbox viewports.
pub fn rasterize_diagram_for_viewport(
    src: &str,
    raw: bool,
    dark: bool,
    spec: ViewportRasterSpec,
    svg_renderer: &SvgRenderer,
) -> Result<CachedDiagram, String> {
    let ResolvedParsedTree {
        tree,
        width,
        height,
        kind,
        plan,
        text_overlay,
        hit_index,
    } = resolve_parsed_tree(src, raw, dark, spec, svg_renderer)?;
    let (rw, rh) = if plan.supersample_2x {
        (plan.px_w.saturating_mul(2), plan.px_h.saturating_mul(2))
    } else {
        (plan.px_w, plan.px_h)
    };
    let (raw_img, raw_bytes) = render_parsed_locked(&tree, rw, rh, svg_renderer)?;
    let (render_image, byte_size) = if plan.supersample_2x {
        let down = raw_img.as_bytes(0).and_then(|bgra| {
            downsample_bgra_2x_premultiplied(bgra, plan.px_w as usize, plan.px_h as usize)
        });
        drop(raw_img);
        if let Some(bgra) = down
            && let Some(img) = bgra_to_render_image(
                plan.px_w as u32,
                plan.px_h as u32,
                &bgra,
                svg_renderer.clone(),
            )
        {
            let bytes = render_image_byte_size(&img);
            (img, bytes)
        } else {
            render_parsed_locked(&tree, plan.px_w, plan.px_h, svg_renderer)?
        }
    } else {
        (raw_img, raw_bytes)
    };
    let overlay_bytes = text_overlay
        .as_deref()
        .map_or(0, DiagramTextOverlay::estimated_bytes);
    let hit_bytes = hit_index
        .as_deref()
        .map_or(0, DiagramHitIndex::estimated_bytes);
    Ok(CachedDiagram {
        render_image,
        width,
        height,
        byte_size: byte_size
            .saturating_add(overlay_bytes)
            .saturating_add(hit_bytes),
        kind,
        crop: plan.crop,
        text_overlay,
        hit_index,
    })
}

/// Computes the intrinsic SVG `(width, height)` of a Mermaid or raw SVG diagram (`T3`/`V7`).
pub(super) fn compute_diagram_natural_size(
    source: &str,
    raw: bool,
    dark: bool,
) -> Option<(f32, f32)> {
    if raw {
        if source.len() > MAX_INPUT_BYTES || find_svg_open_tag(source.trim()).is_none() {
            None
        } else {
            Some(parse_svg_dimensions(source.trim()))
        }
    } else {
        render_mermaid(source, dark)
            .ok()
            .map(|d| (d.width, d.height))
    }
}

/// Display sizing parameters for inline diagram rasterization (`V4`: independent of column width).
#[derive(Debug, Clone, Copy)]
pub struct DiagramRasterSpec {
    pub scale_factor: f32,
}

/// Renders and rasterizes a Mermaid or raw SVG diagram at natural inline display resolution (`D1`),
/// splitting Mermaid `<text>` into a native GPUI overlay whenever inline scale stays `>= 6.0 CSS px`.
pub fn rasterize_diagram_for_inline(
    src: &str,
    raw: bool,
    dark: bool,
    spec: DiagramRasterSpec,
    svg: &SvgRenderer,
) -> Result<CachedDiagram, String> {
    let d = if raw {
        render_svg_diagram(src)?
    } else {
        render_mermaid_svg(src, dark)?
    };
    let (disp_w, disp_h) = compute_inline_display_size(d.width, d.height);
    let inline_scale = (disp_w / d.width.max(1.0)).min(disp_h / d.height.max(1.0));
    let (px_w, px_h) = compute_inline_raster_size(d.width, d.height, spec.scale_factor);
    let (shapes_buf, text_overlay) = if should_use_native_text_overlay(raw, inline_scale, 1) {
        let hex = diagram_theme_hex(dark);
        match split_shapes_and_text_runs(&d.svg, &d.text_boxes, &hex.text) {
            Some((shapes, overlay)) => (Some(shapes), Some(Arc::new(overlay))),
            None => (None, None),
        }
    } else {
        (None, None)
    };
    let svg_bytes = shapes_buf.as_deref().unwrap_or(&d.svg);
    let (render_image, byte_size) = rasterize_svg_at_size(svg_bytes, px_w, px_h, svg)?;
    let overlay_bytes = text_overlay
        .as_deref()
        .map_or(0, DiagramTextOverlay::estimated_bytes);
    let hit_bytes = d
        .hit_index
        .as_deref()
        .map_or(0, DiagramHitIndex::estimated_bytes);
    Ok(CachedDiagram {
        render_image,
        width: d.width,
        height: d.height,
        byte_size: byte_size
            .saturating_add(overlay_bytes)
            .saturating_add(hit_bytes),
        kind: d.kind,
        crop: None,
        text_overlay,
        hit_index: d.hit_index,
    })
}

/// Always rasterizes the untouched full SVG (`shapes_only = false`) for PNG export so
/// native-overlay diagrams never export blank-text PNGs.
pub fn rasterize_diagram_for_export(
    src: &str,
    raw: bool,
    dark: bool,
    scale_factor: f32,
    svg: &SvgRenderer,
) -> Result<Arc<RenderImage>, String> {
    let d = if raw {
        render_svg_diagram(src)?
    } else {
        render_mermaid_svg(src, dark)?
    };
    let (px_w, px_h) = compute_inline_raster_size(d.width, d.height, scale_factor);
    rasterize_svg_at_size(&d.svg, px_w, px_h, svg).map(|(img, _)| img)
}

pub fn rasterize_diagram_for_lightbox(
    src: &str,
    raw: bool,
    dark: bool,
    scale_factor: f32,
    svg: &SvgRenderer,
) -> Result<Arc<RenderImage>, String> {
    rasterize_diagram_for_viewport(
        src,
        raw,
        dark,
        ViewportRasterSpec::default_fit(scale_factor),
        svg,
    )
    .map(|d| d.render_image)
}

/// Premultiplied-alpha 2×2 area-average box filter downsampling straight BGRA8 `(2*dst_w, 2*dst_h)`
/// pixels to `(dst_w, dst_h)` without dark halos on transparent glyph edges.
pub fn downsample_bgra_2x_premultiplied(src: &[u8], dst_w: usize, dst_h: usize) -> Option<Vec<u8>> {
    let (src_w, src_h) = (dst_w.checked_mul(2)?, dst_h.checked_mul(2)?);
    if dst_w == 0 || dst_h == 0 || src.len() != src_w.checked_mul(src_h)?.checked_mul(4)? {
        return None;
    }
    let src_stride = src_w * 4;
    let mut out = vec![0u8; dst_w * dst_h * 4];
    for y in 0..dst_h {
        let (r0, dst_row) = ((y * 2) * src_stride, y * dst_w * 4);
        let r1 = r0 + src_stride;
        for x in 0..dst_w {
            let sx = x * 8;
            let (mut pb, mut pg, mut pr, mut sa) = (0u32, 0u32, 0u32, 0u32);
            for off in [r0 + sx, r0 + sx + 4, r1 + sx, r1 + sx + 4] {
                let a = u32::from(src[off + 3]);
                pb += u32::from(src[off]) * a;
                pg += u32::from(src[off + 1]) * a;
                pr += u32::from(src[off + 2]) * a;
                sa += a;
            }
            if sa > 0 {
                let (d, half) = (dst_row + x * 4, sa / 2);
                out[d] = ((pb + half) / sa).min(255) as u8;
                out[d + 1] = ((pg + half) / sa).min(255) as u8;
                out[d + 2] = ((pr + half) / sa).min(255) as u8;
                out[d + 3] = ((sa + 2) / 4).min(255) as u8;
            }
        }
    }
    Some(out)
}

/// Packs straight top-down BGRA8 pixels into a 70-byte `BITMAPV3HEADER` (`BI_BITFIELDS`) BMP
/// preserving full 8-bit alpha and builds a GPUI `RenderImage` with zero new crate dependencies.
pub fn bgra_to_render_image(
    width: u32,
    height: u32,
    bgra: &[u8],
    svg: SvgRenderer,
) -> Option<Arc<RenderImage>> {
    let pixel_bytes = u32::try_from(bgra.len()).ok()?;
    let file_size = 70u32.checked_add(pixel_bytes)?;
    let mut hdr = [0u8; 70];
    hdr[0..2].copy_from_slice(b"BM");
    hdr[26..30].copy_from_slice(&[1, 0, 32, 0]);
    for (off, val) in [
        (2, file_size),
        (10, 70),
        (14, 56),
        (18, width),
        (22, (-(height as i32)) as u32),
        (30, 3),
        (34, pixel_bytes),
        (54, 0x00FF_0000),
        (58, 0x0000_FF00),
        (62, 0x0000_00FF),
        (66, 0xFF00_0000),
    ] {
        hdr[off..off + 4].copy_from_slice(&val.to_le_bytes());
    }
    let mut bmp = Vec::with_capacity(file_size as usize);
    bmp.extend_from_slice(&hdr);
    bmp.extend_from_slice(bgra);
    Image::from_bytes(ImageFormat::Bmp, bmp)
        .to_image_data(svg)
        .ok()
}

/// Tightens `DiagramData::Graph` (flowchart/state/class/ER) canvas bounds around visible nodes,
/// visible subgraphs, routed edges, edge labels, and state notes (`L3`), removing empty vertical
/// and horizontal slack left by hidden anchor nodes or unshrunk layout bounds.
pub(super) fn tighten_graph_layout_bounds(layout: &mut mermaid_rs_renderer::Layout) {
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
