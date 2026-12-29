//! Magic-byte, dimension, EXIF, and alpha validation for Tier 3 binary media artifact blobs.

use std::io::Cursor;

use sage_core::artifacts::{
    ARTIFACT_MEDIA_MANIFEST_VERSION, ArtifactKind, ArtifactMediaManifest, ArtifactMediaSource,
    MAX_ARTIFACT_BLOB_BYTES, MAX_ARTIFACT_IMAGE_EDGE_PX,
};
use sage_core::error::{AppError, AppResult};
use sha2::{Digest, Sha256};

use crate::normalize::exif_orientation;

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

pub fn probe_media_blob(
    bytes: &[u8],
    ext_hint: Option<&str>,
) -> AppResult<(ArtifactKind, ArtifactMediaManifest)> {
    if bytes.is_empty() {
        return Err(bad("media blob must not be empty"));
    }
    if bytes.len() > MAX_ARTIFACT_BLOB_BYTES {
        return Err(AppError::ResourceLimit(
            "media blob exceeds 16 MiB limit".into(),
        ));
    }
    let hint = ext_hint.map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase());
    let (kind, mime, ext, dims, has_alpha) = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let (w, h, alpha) = probe_png(bytes)?;
        (ArtifactKind::Image, "image/png", "png", Some((w, h)), alpha)
    } else if bytes.starts_with(b"\xFF\xD8\xFF") {
        let (w, h) = probe_jpeg(bytes)?;
        (
            ArtifactKind::Image,
            "image/jpeg",
            "jpg",
            Some((w, h)),
            false,
        )
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        let (w, h, alpha) = probe_webp(bytes)?;
        (
            ArtifactKind::Image,
            "image/webp",
            "webp",
            Some((w, h)),
            alpha,
        )
    } else if bytes.len() >= 10 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        let dims = check_dims(
            u16::from_le_bytes([bytes[6], bytes[7]]) as u32,
            u16::from_le_bytes([bytes[8], bytes[9]]) as u32,
        )?;
        (ArtifactKind::Image, "image/gif", "gif", Some(dims), true)
    } else {
        let (k, m, e) = probe_av(bytes, hint.as_deref())
            .ok_or_else(|| bad("unsupported or corrupt binary media format"))?;
        (k, m, e, None, false)
    };
    let manifest = ArtifactMediaManifest {
        sage_media: ARTIFACT_MEDIA_MANIFEST_VERSION,
        source: ArtifactMediaSource::Blob,
        sha256: Some(format!("{:x}", Sha256::digest(bytes))),
        ext: Some(ext.to_owned()),
        root_id: None,
        relative_path: None,
        mime: mime.to_owned(),
        bytes: bytes.len() as u64,
        width: dims.map(|(w, _)| w),
        height: dims.map(|(_, h)| h),
        has_alpha,
    };
    Ok((kind, manifest))
}

fn probe_png(b: &[u8]) -> AppResult<(u32, u32, bool)> {
    if b.len() < 29 || &b[12..16] != b"IHDR" {
        return Err(bad("PNG is corrupt or missing IHDR"));
    }
    let (w, h) = check_dims(
        u32::from_be_bytes([b[16], b[17], b[18], b[19]]),
        u32::from_be_bytes([b[20], b[21], b[22], b[23]]),
    )?;
    let (mut alpha, mut pos, mut n) = (matches!(b[25], 4 | 6), 8usize, 0usize);
    while !alpha && pos + 12 <= b.len() && n < 64 {
        let len = u32::from_be_bytes([b[pos], b[pos + 1], b[pos + 2], b[pos + 3]]) as usize;
        match &b[pos + 4..pos + 8] {
            b"tRNS" => alpha = true,
            b"IDAT" | b"IEND" => break,
            _ => {}
        }
        let Some(next) = pos.checked_add(12).and_then(|v| v.checked_add(len)) else {
            break;
        };
        (pos, n) = (next, n + 1);
    }
    Ok((w, h, alpha))
}

fn probe_jpeg(b: &[u8]) -> AppResult<(u32, u32)> {
    let mut dec = jpeg_decoder::Decoder::new(Cursor::new(b));
    dec.read_info().map_err(|_| bad("JPEG header is corrupt"))?;
    let info = dec.info().ok_or_else(|| bad("JPEG missing dimensions"))?;
    let (rw, rh) = (u32::from(info.width), u32::from(info.height));
    let swap = dec.exif_data().map_or(1, exif_orientation) >= 5;
    check_dims(if swap { rh } else { rw }, if swap { rw } else { rh })
}

fn probe_webp(b: &[u8]) -> AppResult<(u32, u32, bool)> {
    let (w, h, alpha) = match b.get(12..16) {
        Some(b"VP8X") if b.len() >= 30 => (
            1 + u32::from_le_bytes([b[24], b[25], b[26], 0]),
            1 + u32::from_le_bytes([b[27], b[28], b[29], 0]),
            (b[20] & 0x10) != 0,
        ),
        Some(b"VP8 ") if b.len() >= 30 && b[23..26] == [0x9D, 0x01, 0x2A] => (
            u32::from(u16::from_le_bytes([b[26], b[27]]) & 0x3FFF),
            u32::from(u16::from_le_bytes([b[28], b[29]]) & 0x3FFF),
            false,
        ),
        Some(b"VP8L") if b.len() >= 25 && b[20] == 0x2F => {
            let bits = u32::from_le_bytes([b[21], b[22], b[23], b[24]]);
            (
                (bits & 0x3FFF) + 1,
                ((bits >> 14) & 0x3FFF) + 1,
                ((bits >> 28) & 1) != 0,
            )
        }
        _ => return Err(bad("WebP bitstream chunk is unsupported or corrupt")),
    };
    let (w, h) = check_dims(w, h)?;
    Ok((w, h, alpha))
}

fn probe_av(b: &[u8], hint: Option<&str>) -> Option<(ArtifactKind, &'static str, &'static str)> {
    if b.len() >= 12 && &b[4..8] == b"ftyp" {
        return Some(if &b[8..12] == b"qt  " || hint == Some("mov") {
            (ArtifactKind::Video, "video/quicktime", "mov")
        } else {
            (ArtifactKind::Video, "video/mp4", "mp4")
        });
    }
    if b.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some((ArtifactKind::Video, "video/webm", "webm"));
    }
    if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WAVE" {
        return Some((ArtifactKind::Audio, "audio/wav", "wav"));
    }
    if b.starts_with(b"OggS") {
        return Some((ArtifactKind::Audio, "audio/ogg", "ogg"));
    }
    if b.starts_with(b"fLaC") {
        return Some((ArtifactKind::Audio, "audio/flac", "flac"));
    }
    if b.starts_with(b"ID3") || (b.len() >= 2 && b[0] == 0xFF && (b[1] & 0xE0) == 0xE0) {
        return Some((ArtifactKind::Audio, "audio/mpeg", "mp3"));
    }
    None
}
