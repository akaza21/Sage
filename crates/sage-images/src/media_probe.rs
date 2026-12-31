//! Magic-byte, dimension, EXIF, animation, and alpha probing for media blobs and headers.

use std::io::Cursor;

use sage_core::artifacts::{
    ARTIFACT_MEDIA_MANIFEST_VERSION, ArtifactKind, ArtifactMediaManifest, ArtifactMediaSource,
    MAX_ARTIFACT_BLOB_BYTES, MAX_ARTIFACT_IMAGE_EDGE_PX,
};
use sage_core::error::{AppError, AppResult};
use sha2::{Digest, Sha256};

use crate::media_probe_av::probe_av;
use crate::normalize::exif_orientation;

const MAX_GIF_HEADER_SCAN_BYTES: usize = 64 * 1024;
const MAX_GIF_HEADER_BLOCKS: usize = 256;

/// Image container format detected from header bytes without pixel decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageHeaderFormat {
    Png,
    Jpeg,
    Webp,
    Gif,
    Bmp,
}

impl ImageHeaderFormat {
    pub const fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Gif => "image/gif",
            Self::Bmp => "image/bmp",
        }
    }

    pub const fn ext(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Gif => "gif",
            Self::Bmp => "bmp",
        }
    }
}

/// Header-only image dimensions, animation flag, and estimated RGBA8 decode size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageHeaderInfo {
    pub format: ImageHeaderFormat,
    pub width: u32,
    pub height: u32,
    pub has_alpha: bool,
    pub is_animated: bool,
    pub estimated_decoded_bytes: u64,
}

/// Lightweight prefix-only media probe result avoiding full-file reads/decodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaPrefixInfo {
    pub kind: ArtifactKind,
    pub mime: &'static str,
    pub ext: &'static str,
    pub total_bytes: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub has_alpha: bool,
    pub is_animated: bool,
    pub estimated_decoded_bytes: Option<u64>,
}

fn bad(msg: &str) -> AppError {
    AppError::InvalidRequest(msg.into())
}

fn check_dims(w: u32, h: u32) -> AppResult<(u32, u32)> {
    if w == 0 || h == 0 {
        return Err(bad("image reports zero dimensions"));
    }
    if w > MAX_ARTIFACT_IMAGE_EDGE_PX || h > MAX_ARTIFACT_IMAGE_EDGE_PX {
        return Err(AppError::ResourceLimit(format!(
            "image {w}x{h} exceeds {MAX_ARTIFACT_IMAGE_EDGE_PX}px cap"
        )));
    }
    Ok((w, h))
}

fn estimated_rgba_bytes(w: u32, h: u32) -> u64 {
    u64::from(w).saturating_mul(u64::from(h)).saturating_mul(4)
}

/// Probes image format, upright dimensions, alpha, animation flag, and estimated
/// decoded RGBA8 byte size from header/prefix bytes without decoding pixels.
pub fn probe_image_header(bytes: &[u8]) -> AppResult<ImageHeaderInfo> {
    if bytes.is_empty() {
        return Err(bad("image header bytes must not be empty"));
    }
    let (format, w, h, has_alpha, is_animated) = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let (w, h, alpha, animated) = probe_png(bytes)?;
        (ImageHeaderFormat::Png, w, h, alpha, animated)
    } else if bytes.starts_with(b"\xFF\xD8\xFF") {
        let (w, h) = probe_jpeg(bytes)?;
        (ImageHeaderFormat::Jpeg, w, h, false, false)
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        let (w, h, alpha, animated) = probe_webp(bytes)?;
        (ImageHeaderFormat::Webp, w, h, alpha, animated)
    } else if bytes.len() >= 10 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        let (w, h) = check_dims(
            u16::from_le_bytes([bytes[6], bytes[7]]) as u32,
            u16::from_le_bytes([bytes[8], bytes[9]]) as u32,
        )?;
        let animated = probe_gif_animated(bytes);
        (ImageHeaderFormat::Gif, w, h, true, animated)
    } else if bytes.starts_with(b"BM") {
        let (w, h, alpha) = probe_bmp(bytes)?;
        (ImageHeaderFormat::Bmp, w, h, alpha, false)
    } else {
        return Err(bad("unsupported or corrupt image header"));
    };
    Ok(ImageHeaderInfo {
        format,
        width: w,
        height: h,
        has_alpha,
        is_animated,
        estimated_decoded_bytes: estimated_rgba_bytes(w, h),
    })
}

/// Probes a small leading byte range of a remote or local media blob without
/// fetching, hashing, or decoding the full file.
pub fn probe_media_prefix(
    prefix: &[u8],
    total_bytes: u64,
    ext_hint: Option<&str>,
) -> AppResult<MediaPrefixInfo> {
    if prefix.is_empty() || total_bytes == 0 {
        return Err(bad("media blob must not be empty"));
    }
    if total_bytes > MAX_ARTIFACT_BLOB_BYTES as u64 {
        return Err(AppError::ResourceLimit(
            "media blob exceeds 16 MiB limit".into(),
        ));
    }
    let is_admitted_image = prefix.starts_with(b"\x89PNG\r\n\x1a\n")
        || prefix.starts_with(b"\xFF\xD8\xFF")
        || (prefix.len() >= 12 && &prefix[..4] == b"RIFF" && &prefix[8..12] == b"WEBP")
        || (prefix.len() >= 10 && (prefix.starts_with(b"GIF87a") || prefix.starts_with(b"GIF89a")));
    if is_admitted_image {
        let img = probe_image_header(prefix)?;
        return Ok(MediaPrefixInfo {
            kind: ArtifactKind::Image,
            mime: img.format.mime(),
            ext: img.format.ext(),
            total_bytes,
            width: Some(img.width),
            height: Some(img.height),
            has_alpha: img.has_alpha,
            is_animated: img.is_animated,
            estimated_decoded_bytes: Some(img.estimated_decoded_bytes),
        });
    }
    let hint = ext_hint.map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase());
    let (kind, mime, ext) = probe_av(prefix, hint.as_deref())
        .ok_or_else(|| bad("unsupported or corrupt binary media format"))?;
    Ok(MediaPrefixInfo {
        kind,
        mime,
        ext,
        total_bytes,
        width: None,
        height: None,
        has_alpha: false,
        is_animated: false,
        estimated_decoded_bytes: None,
    })
}

pub fn probe_media_blob(
    bytes: &[u8],
    ext_hint: Option<&str>,
) -> AppResult<(ArtifactKind, ArtifactMediaManifest)> {
    let prefix = probe_media_prefix(bytes, bytes.len() as u64, ext_hint)?;
    let manifest = ArtifactMediaManifest {
        sage_media: ARTIFACT_MEDIA_MANIFEST_VERSION,
        source: ArtifactMediaSource::Blob,
        sha256: Some(format!("{:x}", Sha256::digest(bytes))),
        ext: Some(prefix.ext.to_owned()),
        root_id: None,
        relative_path: None,
        mime: prefix.mime.to_owned(),
        bytes: bytes.len() as u64,
        width: prefix.width,
        height: prefix.height,
        has_alpha: prefix.has_alpha,
    };
    Ok((prefix.kind, manifest))
}

fn probe_png(b: &[u8]) -> AppResult<(u32, u32, bool, bool)> {
    if b.len() < 29 || &b[12..16] != b"IHDR" {
        return Err(bad("PNG is corrupt or missing IHDR"));
    }
    let (w, h) = check_dims(
        u32::from_be_bytes([b[16], b[17], b[18], b[19]]),
        u32::from_be_bytes([b[20], b[21], b[22], b[23]]),
    )?;
    let (mut alpha, mut animated, mut pos, mut n) = (matches!(b[25], 4 | 6), false, 8usize, 0usize);
    while pos + 12 <= b.len() && n < 64 {
        let len = u32::from_be_bytes([b[pos], b[pos + 1], b[pos + 2], b[pos + 3]]) as usize;
        match &b[pos + 4..pos + 8] {
            b"tRNS" => alpha = true,
            b"acTL" => {
                if len >= 4 && pos + 12 <= b.len() {
                    let frames =
                        u32::from_be_bytes([b[pos + 8], b[pos + 9], b[pos + 10], b[pos + 11]]);
                    animated = frames > 1;
                } else {
                    animated = true;
                }
            }
            b"IDAT" | b"IEND" => break,
            _ => {}
        }
        let Some(next) = pos.checked_add(12).and_then(|v| v.checked_add(len)) else {
            break;
        };
        (pos, n) = (next, n + 1);
    }
    Ok((w, h, alpha, animated))
}

fn probe_jpeg(b: &[u8]) -> AppResult<(u32, u32)> {
    let mut dec = jpeg_decoder::Decoder::new(Cursor::new(b));
    dec.read_info().map_err(|_| bad("JPEG header is corrupt"))?;
    let info = dec.info().ok_or_else(|| bad("JPEG missing dimensions"))?;
    let (rw, rh) = (u32::from(info.width), u32::from(info.height));
    let swap = dec.exif_data().map_or(1, exif_orientation) >= 5;
    check_dims(if swap { rh } else { rw }, if swap { rw } else { rh })
}

fn probe_webp(b: &[u8]) -> AppResult<(u32, u32, bool, bool)> {
    let (w, h, alpha, animated) = match b.get(12..16) {
        Some(b"VP8X") if b.len() >= 30 => (
            1 + u32::from_le_bytes([b[24], b[25], b[26], 0]),
            1 + u32::from_le_bytes([b[27], b[28], b[29], 0]),
            (b[20] & 0x10) != 0,
            (b[20] & 0x02) != 0,
        ),
        Some(b"VP8 ") if b.len() >= 30 && b[23..26] == [0x9D, 0x01, 0x2A] => (
            u32::from(u16::from_le_bytes([b[26], b[27]]) & 0x3FFF),
            u32::from(u16::from_le_bytes([b[28], b[29]]) & 0x3FFF),
            false,
            false,
        ),
        Some(b"VP8L") if b.len() >= 25 && b[20] == 0x2F => {
            let bits = u32::from_le_bytes([b[21], b[22], b[23], b[24]]);
            (
                (bits & 0x3FFF) + 1,
                ((bits >> 14) & 0x3FFF) + 1,
                ((bits >> 28) & 1) != 0,
                false,
            )
        }
        _ => return Err(bad("WebP bitstream chunk is unsupported or corrupt")),
    };
    let (w, h) = check_dims(w, h)?;
    Ok((w, h, alpha, animated))
}

fn probe_gif_animated(b: &[u8]) -> bool {
    let limit = b.len().min(MAX_GIF_HEADER_SCAN_BYTES);
    if limit < 13 {
        return false;
    }
    let packed = b[10];
    let mut pos = 13usize;
    if (packed & 0x80) != 0 {
        let gct_entries = 1usize << ((packed & 0x07) + 1);
        pos = pos.saturating_add(gct_entries.saturating_mul(3));
    }
    let mut frames = 0usize;
    let mut blocks = 0usize;
    while pos < limit && blocks < MAX_GIF_HEADER_BLOCKS {
        blocks += 1;
        match b[pos] {
            0x3B => break,
            0x21 => {
                if pos + 2 > limit {
                    break;
                }
                pos += 2;
                pos = skip_gif_subblocks(b, pos, limit);
            }
            0x2C => {
                frames += 1;
                if frames >= 2 {
                    return true;
                }
                if pos + 10 > limit {
                    break;
                }
                let local_packed = b[pos + 9];
                pos += 10;
                if (local_packed & 0x80) != 0 {
                    let lct_entries = 1usize << ((local_packed & 0x07) + 1);
                    pos = pos.saturating_add(lct_entries.saturating_mul(3));
                }
                if pos >= limit {
                    break;
                }
                pos += 1; // LZW minimum code size
                pos = skip_gif_subblocks(b, pos, limit);
            }
            _ => break,
        }
    }
    false
}

fn skip_gif_subblocks(b: &[u8], mut pos: usize, limit: usize) -> usize {
    let mut sub = 0usize;
    while pos < limit && sub < 4096 {
        sub += 1;
        let len = b[pos] as usize;
        pos += 1;
        if len == 0 {
            return pos;
        }
        pos = pos.saturating_add(len);
    }
    limit
}

fn probe_bmp(b: &[u8]) -> AppResult<(u32, u32, bool)> {
    if b.len() < 54 || &b[0..2] != b"BM" {
        return Err(bad("BMP header is invalid or truncated"));
    }
    let header_size = u32::from_le_bytes([b[14], b[15], b[16], b[17]]);
    let width_i = i32::from_le_bytes([b[18], b[19], b[20], b[21]]);
    let height_i = i32::from_le_bytes([b[22], b[23], b[24], b[25]]);
    let planes = u16::from_le_bytes([b[26], b[27]]);
    let bit_count = u16::from_le_bytes([b[28], b[29]]);
    let compression = u32::from_le_bytes([b[30], b[31], b[32], b[33]]);
    if header_size < 40 || width_i <= 0 || height_i == 0 || planes != 1 {
        return Err(bad("BMP header has invalid dimensions"));
    }
    if !matches!((bit_count, compression), (24, 0) | (32, 0 | 3)) {
        return Err(bad("unsupported BMP pixel format"));
    }
    let (w, h) = check_dims(width_i as u32, height_i.unsigned_abs())?;
    Ok((w, h, bit_count == 32))
}
