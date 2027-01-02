//! Shared image decoding, format/dimension inspection, GPU texture eviction, and checkerboard
//! backdrop helpers used across core, diagrams, editor, chat, and shell.

use std::path::Path;
use std::sync::Arc;

use base64::Engine as _;
use gpui::{
    AnyElement, App, Image, ImageFormat, RenderImage, SvgRenderer, canvas, fill, point, prelude::*,
    px, size,
};
use sage_core::error::{AppError, AppResult};
use sage_domain::resource::ResourceRef;

pub use crate::image_size::image_dimensions;
use crate::runtime::BackendRuntime;
use crate::theme::SagePalette;

const MAX_IMAGE_EDGE_PX: u32 = 8192;
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;

pub fn image_format_for_path(path: &str) -> Option<ImageFormat> {
    let ext = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "webp" => Some(ImageFormat::Webp),
        "gif" => Some(ImageFormat::Gif),
        "bmp" => Some(ImageFormat::Bmp),
        "svg" => Some(ImageFormat::Svg),
        _ => None,
    }
}

pub fn image_format_label(f: ImageFormat) -> String {
    match f {
        ImageFormat::Jpeg => "JPEG".into(),
        _ => f.extension().to_ascii_uppercase(),
    }
}

pub fn format_byte_size(bytes: usize) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KiB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MiB", bytes as f64 / 1_048_576.0),
    }
}

pub fn image_facts(bytes: usize, dimensions: Option<(u32, u32)>) -> String {
    let dimensions = dimensions.map(|(width, height)| format!("{width} × {height}"));
    let bytes = (bytes > 0).then(|| format_byte_size(bytes));
    let facts: Vec<_> = dimensions.into_iter().chain(bytes).collect();
    facts.join(" · ")
}

/// Evicts a GPU `RenderImage` from every window's sprite atlas, including the currently
/// updating window (which GPUI temporarily removes from `cx.windows` during render/listeners).
pub fn drop_render_image(image: Arc<RenderImage>, cx: &mut App) {
    let deferred = image.clone();
    cx.drop_image(image, None);
    cx.defer(move |cx| {
        cx.drop_image(deferred, None);
    });
}

pub type DecodedImage = (Arc<RenderImage>, usize, Option<(u32, u32)>);

pub fn decode_render_image(
    format: ImageFormat,
    bytes: Vec<u8>,
    svg_renderer: SvgRenderer,
) -> AppResult<DecodedImage> {
    let (len, parsed) = (bytes.len(), image_dimensions(format, &bytes));
    if let Some((w, h)) = parsed
        && (w > MAX_IMAGE_EDGE_PX || h > MAX_IMAGE_EDGE_PX)
    {
        return Err(AppError::ResourceLimit(format!(
            "Image dimensions {w}×{h} exceed {MAX_IMAGE_EDGE_PX}px limit."
        )));
    }
    let image = Image::from_bytes(format, bytes)
        .to_image_data(svg_renderer)
        .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    let dims = parsed.or_else(|| {
        let s = image.size(0);
        (s.width.0 > 0 && s.height.0 > 0).then_some((s.width.0 as u32, s.height.0 as u32))
    });
    Ok((image, len, dims))
}

pub fn render_checkerboard_backdrop(p: SagePalette) -> AnyElement {
    let (tile_a, tile_b) = p.checker_tiles();
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            window.paint_quad(fill(bounds, tile_a));
            let cell = px(10.0);
            let cols = (f32::from(bounds.size.width) / 10.0)
                .ceil()
                .clamp(0.0, 256.0) as usize;
            let rows = (f32::from(bounds.size.height) / 10.0)
                .ceil()
                .clamp(0.0, 256.0) as usize;
            for r in 0..rows {
                let y = bounds.origin.y + cell * r as f32;
                let h = cell.min((bounds.origin.y + bounds.size.height - y).max(px(0.0)));
                let start_c = r % 2;
                let mut c = start_c;
                while c < cols {
                    let x = bounds.origin.x + cell * c as f32;
                    let w = cell.min((bounds.origin.x + bounds.size.width - x).max(px(0.0)));
                    window.paint_quad(fill(gpui::Bounds::new(point(x, y), size(w, h)), tile_b));
                    c += 2;
                }
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

fn raster_format(kind: &str) -> Option<ImageFormat> {
    Some(match kind.trim().to_ascii_lowercase().as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "webp" => ImageFormat::Webp,
        "gif" => ImageFormat::Gif,
        "bmp" => ImageFormat::Bmp,
        _ => return None,
    })
}

pub fn format_of_file(path: &str) -> Option<ImageFormat> {
    raster_format(Path::new(path).extension()?.to_str()?)
}

fn bounded_image(format: ImageFormat, bytes: Vec<u8>) -> Option<Arc<Image>> {
    let fits = !bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES;
    fits.then(|| Arc::new(Image::from_bytes(format, bytes)))
}

pub fn decode_data_url_image(data_url: &str) -> Option<Arc<Image>> {
    let (kind, encoded) = data_url.strip_prefix("data:")?.split_once(";base64,")?;
    let (group, kind) = kind.split_once('/')?;
    let format = raster_format(kind).filter(|_| group.trim().eq_ignore_ascii_case("image"))?;
    if encoded.len() > (MAX_IMAGE_BYTES * 4) / 3 {
        return None;
    }
    let decoder = base64::engine::general_purpose::STANDARD;
    bounded_image(format, decoder.decode(encoded).ok()?)
}

pub fn decode_workspace_image(
    runtime: &BackendRuntime,
    project_id: &str,
    file: &ResourceRef,
) -> Option<Arc<Image>> {
    let format = format_of_file(&file.relative_path)?;
    bounded_image(format, runtime.read_image_file(project_id, file).ok()?)
}
