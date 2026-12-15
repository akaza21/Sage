//! Pure Mermaid & SVG rasterization entry points for inline display and fullscreen Lightbox (`W6`).

use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash as _, Hasher as _};
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{RenderImage, SvgRenderer};

use super::normalize::LightboxRasterSpec;
use super::svg_safe::{
    find_svg_open_tag, parse_svg_dimensions, rasterize_svg_for_display, rasterize_svg_for_lightbox,
};
use super::{MAX_INPUT_BYTES, render_mermaid, render_mermaid_svg, render_svg_diagram};

const NATURAL_SIZE_CACHE_CAP: usize = 64;
type NaturalSizeEntry = (u64, usize, bool, f32, f32);
static NATURAL_SIZE_CACHE: OnceLock<Mutex<VecDeque<NaturalSizeEntry>>> = OnceLock::new();

/// Computes and caches the intrinsic SVG `(width, height)` of a Mermaid or raw SVG diagram
/// BEFORE pixel rasterization (`T3`) so cold placeholders match the exact rendered height from
/// frame 1 without jumping from a fixed fallback height.
pub fn measure_diagram_natural_size(source: &str, raw: bool, dark: bool) -> Option<(f32, f32)> {
    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    let hash = hasher.finish();
    let len = source.len();
    let cache = NATURAL_SIZE_CACHE
        .get_or_init(|| Mutex::new(VecDeque::with_capacity(NATURAL_SIZE_CACHE_CAP)));
    if let Ok(guard) = cache.lock()
        && let Some(&(_, _, _, w, h)) = guard
            .iter()
            .find(|&&(eh, el, er, _, _)| eh == hash && el == len && er == raw)
    {
        return Some((w, h));
    }
    let dims = if raw {
        if source.len() > MAX_INPUT_BYTES || find_svg_open_tag(source.trim()).is_none() {
            return None;
        }
        Some(parse_svg_dimensions(source.trim()))
    } else {
        render_mermaid(source, dark)
            .ok()
            .map(|d| (d.width, d.height))
    }?;
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= NATURAL_SIZE_CACHE_CAP {
            guard.pop_front();
        }
        guard.push_back((hash, len, raw, dims.0, dims.1));
    }
    Some(dims)
}

/// Display sizing parameters for inline diagram rasterization (`V4`: independent of column width).
#[derive(Debug, Clone, Copy)]
pub struct DiagramRasterSpec {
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
