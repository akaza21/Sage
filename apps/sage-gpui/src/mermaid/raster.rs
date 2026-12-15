//! Pure Mermaid & SVG rasterization entry points for inline display and fullscreen Lightbox (`W6`).

use std::sync::Arc;

use gpui::{RenderImage, SvgRenderer};

use super::normalize::LightboxRasterSpec;
use super::svg_safe::{rasterize_svg_for_display, rasterize_svg_for_lightbox};
use super::{render_mermaid_svg, render_svg_diagram};

/// Display sizing parameters for inline diagram rasterization.
#[derive(Debug, Clone, Copy)]
pub struct DiagramRasterSpec {
    pub max_display_w: f32,
    pub max_display_h: f32,
    pub scale_factor: f32,
}

#[derive(Clone)]
pub struct CachedDiagram {
    pub render_image: Arc<RenderImage>,
    pub width: f32,
    pub height: f32,
    pub byte_size: usize,
    pub kind: &'static str,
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
    let (render_image, byte_size) =
        rasterize_svg_for_display(&d.svg, d.width, d.height, spec.scale_factor, svg)?;
    Ok(CachedDiagram {
        render_image,
        width: d.width,
        height: d.height,
        byte_size,
        kind: d.kind,
    })
}

/// Re-rasterizes a Mermaid or raw SVG diagram at high resolution for the Lightbox viewport & zoom.
/// Callers must release the returned `RenderImage` via `drop_render_image` when the Lightbox closes.
pub fn rasterize_diagram_for_lightbox_view(
    src: &str,
    raw: bool,
    dark: bool,
    spec: LightboxRasterSpec,
    svg: &SvgRenderer,
) -> Result<CachedDiagram, String> {
    let d = if raw {
        render_svg_diagram(src)?
    } else {
        render_mermaid_svg(src, dark)?
    };
    let (render_image, byte_size) =
        rasterize_svg_for_lightbox(&d.svg, d.width, d.height, spec, svg)?;
    Ok(CachedDiagram {
        render_image,
        width: d.width,
        height: d.height,
        byte_size,
        kind: d.kind,
    })
}

pub fn rasterize_diagram_for_lightbox(
    src: &str,
    raw: bool,
    dark: bool,
    scale_factor: f32,
    svg: &SvgRenderer,
) -> Result<Arc<RenderImage>, String> {
    rasterize_diagram_for_lightbox_view(
        src,
        raw,
        dark,
        LightboxRasterSpec::default_fit(scale_factor),
        svg,
    )
    .map(|d| d.render_image)
}
