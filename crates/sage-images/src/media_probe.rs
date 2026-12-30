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

fn probe_av(b: &[u8], _hint: Option<&str>) -> Option<(ArtifactKind, &'static str, &'static str)> {
    if b.len() >= 12 && &b[4..8] == b"ftyp" {
        return probe_ftyp_brand(&b[8..12]);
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
    if is_valid_id3v2(b) || is_valid_mpeg_audio(b) {
        return Some((ArtifactKind::Audio, "audio/mpeg", "mp3"));
    }
    None
}

fn probe_ftyp_brand(brand: &[u8]) -> Option<(ArtifactKind, &'static str, &'static str)> {
    match brand {
        b"qt  " => Some((ArtifactKind::Video, "video/quicktime", "mov")),
        b"isom" | b"iso2" | b"iso3" | b"iso4" | b"iso5" | b"iso6" | b"mp41" | b"mp42" | b"avc1"
        | b"M4V " | b"dash" | b"MSNV" => Some((ArtifactKind::Video, "video/mp4", "mp4")),
        _ => None,
    }
}

fn is_valid_id3v2(b: &[u8]) -> bool {
    b.len() >= 10
        && b.starts_with(b"ID3")
        && b[3] < 0xFF
        && b[4] < 0xFF
        && (b[5] & 0x0F) == 0
        && b[6..10].iter().all(|&x| x < 0x80)
}

fn mpeg_frame_len(hdr: &[u8]) -> Option<usize> {
    if hdr.len() < 4 || hdr[0] != 0xFF || (hdr[1] & 0xE0) != 0xE0 {
        return None;
    }
    let version = (hdr[1] >> 3) & 0x03;
    let layer = (hdr[1] >> 1) & 0x03;
    let br_idx = ((hdr[2] >> 4) & 0x0F) as usize;
    let sr_idx = ((hdr[2] >> 2) & 0x03) as usize;
    let padding = ((hdr[2] >> 1) & 0x01) as usize;
    if version == 1 || layer == 0 || br_idx == 0 || br_idx == 15 || sr_idx == 3 {
        return None;
    }
    let sample_rate = match (version, sr_idx) {
        (3, 0) => 44_100,
        (3, 1) => 48_000,
        (3, 2) => 32_000,
        (2, 0) => 22_050,
        (2, 1) => 24_000,
        (2, 2) => 16_000,
        (0, 0) => 11_025,
        (0, 1) => 12_000,
        (0, 2) => 8_000,
        _ => return None,
    };
    let kbps: usize = match (version == 3, layer) {
        (true, 3) => [
            0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448,
        ][br_idx],
        (true, 2) => [
            0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384,
        ][br_idx],
        (true, 1) => [
            0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
        ][br_idx],
        (false, 3) => [
            0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256,
        ][br_idx],
        (false, 1 | 2) => [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160][br_idx],
        _ => return None,
    };
    let len = if layer == 3 {
        ((12 * kbps * 1000) / sample_rate + padding) * 4
    } else {
        let coef = if version == 3 || layer == 2 { 144 } else { 72 };
        (coef * kbps * 1000) / sample_rate + padding
    };
    (len >= 4).then_some(len)
}

fn is_valid_mpeg_audio(b: &[u8]) -> bool {
    if b.starts_with(&[0xFF, 0xFE]) && b.len() < 32 {
        return false;
    }
    let Some(first_len) = mpeg_frame_len(b) else {
        return false;
    };
    if b.len() >= first_len + 4 {
        mpeg_frame_len(&b[first_len..]).is_some()
    } else {
        b.len() == first_len && !b.starts_with(&[0xFF, 0xFE])
    }
}
