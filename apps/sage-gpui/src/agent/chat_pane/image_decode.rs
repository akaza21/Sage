//! Raster image format detection, header probing via `sage_images::probe_image_header`,
//! RGBA8 footprint estimation, animation-safe thumbnail downscaling, and off-thread decoding (`#1391`).

use std::path::Path;
use std::sync::Arc;

use base64::Engine as _;
use gpui::{Image, ImageFormat};
use sage_core::error::AppError;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::HostId;
use sage_workbench_store::probe_image_header;

use crate::runtime::BackendRuntime;

pub const THUMB_MAX_EDGE_PX: u32 = 384;
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;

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

pub(super) fn format_of_file(path: &str) -> Option<ImageFormat> {
    raster_format(Path::new(path).extension()?.to_str()?)
}

/// Estimates decoded RGBA8 texture footprint via `sage_images::probe_image_header`.
pub fn estimate_decoded_rgba_bytes(encoded: &[u8]) -> usize {
    probe_image_header(encoded)
        .ok()
        .and_then(|info| usize::try_from(info.estimated_decoded_bytes).ok())
        .unwrap_or_else(|| encoded.len().saturating_mul(4))
}

/// Validates dimensions (`<= 8192px`), preserves animated GIF/WebP/APNG playback (`#1375`),
/// and downscales static images wider/taller than `THUMB_MAX_EDGE_PX` off the UI thread (`#1391`).
pub fn downscale_thumbnail_image(format: ImageFormat, bytes: Vec<u8>) -> Option<Arc<Image>> {
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
        return None;
    }
    let probed = match probe_image_header(&bytes) {
        Ok(info) => Some(info),
        Err(AppError::ResourceLimit(_)) => return None,
        Err(_) => None,
    };
    if let Some(info) = probed {
        if info.is_animated {
            return Some(Arc::new(Image::from_bytes(format, bytes)));
        }
        if info.width <= THUMB_MAX_EDGE_PX && info.height <= THUMB_MAX_EDGE_PX {
            return Some(Arc::new(Image::from_bytes(format, bytes)));
        }
    } else if bytes.len() <= 256 * 1024 {
        return Some(Arc::new(Image::from_bytes(format, bytes)));
    }
    if let Some((is_png, thumb)) =
        sage_workbench_store::encode_image_thumbnail(&bytes, THUMB_MAX_EDGE_PX)
    {
        let thumb_fmt = if is_png {
            ImageFormat::Png
        } else {
            ImageFormat::Jpeg
        };
        return Some(Arc::new(Image::from_bytes(thumb_fmt, thumb)));
    }
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

fn image(format: ImageFormat, bytes: Vec<u8>) -> Option<Arc<Image>> {
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
        return None;
    }
    if matches!(probe_image_header(&bytes), Err(AppError::ResourceLimit(_))) {
        return None;
    }
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

fn parse_data_url_bytes(data_url: &str) -> Option<(ImageFormat, Vec<u8>)> {
    let (kind, encoded) = data_url.strip_prefix("data:")?.split_once(";base64,")?;
    let (group, kind) = kind.split_once('/')?;
    let format = raster_format(kind).filter(|_| group.trim().eq_ignore_ascii_case("image"))?;
    if encoded.len() > (MAX_IMAGE_BYTES * 4) / 3 {
        return None;
    }
    let decoder = base64::engine::general_purpose::STANDARD;
    Some((format, decoder.decode(encoded).ok()?))
}

pub(crate) fn decode_data_url_image(data_url: &str) -> Option<Arc<Image>> {
    let (format, bytes) = parse_data_url_bytes(data_url)?;
    image(format, bytes)
}

pub(crate) fn decode_data_url_thumbnail(data_url: &str) -> Option<Arc<Image>> {
    let (format, bytes) = parse_data_url_bytes(data_url)?;
    downscale_thumbnail_image(format, bytes)
}

pub(crate) fn decode_workspace_image(
    runtime: &BackendRuntime,
    project_id: &str,
    file: &ResourceRef,
) -> Option<Arc<Image>> {
    let format = format_of_file(&file.relative_path)?;
    image(format, runtime.read_image_file(project_id, file).ok()?)
}

pub(crate) type WorkspaceThumbnailResult = (Option<Arc<Image>>, Option<(u64, Option<i64>)>);

pub(crate) fn decode_workspace_thumbnail_for_host(
    runtime: &BackendRuntime,
    host: HostId,
    project_id: &str,
    file: &ResourceRef,
) -> WorkspaceThumbnailResult {
    let Some(format) = format_of_file(&file.relative_path) else {
        return (None, None);
    };
    let Ok((bytes, stat)) = runtime.read_image_file_with_stat_for_host(host, project_id, file)
    else {
        return (None, None);
    };
    let disk_version = stat.as_ref().map(BackendRuntime::disk_stat_version);
    (downscale_thumbnail_image(format, bytes), disk_version)
}
