//! Raster image format detection, header dimension probing, and off-thread decoding (`#1391`).

use std::path::Path;
use std::sync::Arc;

use base64::Engine as _;
use gpui::{Image, ImageFormat};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::HostId;

use super::image_budget::downscale_thumbnail_image;
use crate::runtime::BackendRuntime;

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

pub(super) fn probe_header_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return (w > 0 && h > 0).then_some((w, h));
    }
    if bytes.len() >= 10 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
        let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
        return (w > 0 && h > 0).then_some((w, h));
    }
    if bytes.len() >= 26 && bytes.starts_with(b"BM") {
        let w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]).unsigned_abs();
        let h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]).unsigned_abs();
        return (w > 0 && h > 0).then_some((w, h));
    }
    if bytes.len() >= 4 && bytes.starts_with(b"\xFF\xD8\xFF") {
        let mut i = 2usize;
        while i + 9 < bytes.len() {
            if bytes[i] != 0xFF {
                i += 1;
                continue;
            }
            let marker = bytes[i + 1];
            if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
                let h = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
                let w = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]) as u32;
                return (w > 0 && h > 0).then_some((w, h));
            }
            if marker == 0xD8 || marker == 0xD9 || marker == 0x01 || (0xD0..=0xD7).contains(&marker)
            {
                i += 2;
                continue;
            }
            let seg_len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
            if seg_len < 2 {
                break;
            }
            i = i.saturating_add(2 + seg_len);
        }
    }
    if bytes.len() >= 30 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        if &bytes[12..16] == b"VP8X" {
            let w = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
            let h = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
            return (w > 0 && h > 0).then_some((w, h));
        }
        if &bytes[12..16] == b"VP8L" && bytes.len() >= 25 {
            let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
            let w = (bits & 0x3FFF) + 1;
            let h = ((bits >> 14) & 0x3FFF) + 1;
            return (w > 0 && h > 0).then_some((w, h));
        }
        if &bytes[12..16] == b"VP8 " && bytes.len() >= 30 {
            let w = u32::from(u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF);
            let h = u32::from(u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF);
            return (w > 0 && h > 0).then_some((w, h));
        }
    }
    None
}

fn image(format: ImageFormat, bytes: Vec<u8>) -> Option<Arc<Image>> {
    let fits = !bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES;
    fits.then(|| Arc::new(Image::from_bytes(format, bytes)))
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

pub(crate) fn decode_workspace_thumbnail_for_host(
    runtime: &BackendRuntime,
    host: HostId,
    project_id: &str,
    file: &ResourceRef,
) -> Option<Arc<Image>> {
    let format = format_of_file(&file.relative_path)?;
    let (bytes, _stat) = runtime
        .read_image_file_with_stat_for_host(host, project_id, file)
        .ok()?;
    downscale_thumbnail_image(format, bytes)
}
