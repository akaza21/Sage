//! Pure Mermaid & SVG rasterization entry points for inline display and fullscreen Lightbox (`W6`).

use std::sync::Arc;

use gpui::{RenderImage, SvgRenderer};

use super::normalize::{ViewportRasterPlan, ViewportRasterSpec, compute_inline_raster_size};
use super::svg_safe::{
    find_svg_open_tag, parse_svg_dimensions, rasterize_svg_at_size, render_image_byte_size,
    render_parsed_locked,
};
pub use super::viewport_raster::CachedDiagram;
use super::viewport_raster::{
    bgra_to_render_image, content_hash, downsample_bgra_2x_premultiplied, resolve_parsed_tree,
};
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
    let (tree, width, height, kind, plan) =
        resolve_parsed_tree(src, raw, dark, spec, svg_renderer)?;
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
    Ok(CachedDiagram {
        render_image,
        width,
        height,
        byte_size,
        kind,
        crop: plan.crop,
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

/// Renders and rasterizes a Mermaid or raw SVG diagram at natural inline display resolution (`D1`).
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
    let (px_w, px_h) = compute_inline_raster_size(d.width, d.height, spec.scale_factor);
    let (render_image, byte_size) = rasterize_svg_at_size(&d.svg, px_w, px_h, svg)?;
    Ok(CachedDiagram {
        render_image,
        width: d.width,
        height: d.height,
        byte_size,
        kind: d.kind,
        crop: None,
    })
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
