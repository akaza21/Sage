//! Audio/video container header sniffing for Tier 3 media probing.

use sage_core::artifacts::ArtifactKind;

pub(super) fn probe_av(
    b: &[u8],
    _hint: Option<&str>,
) -> Option<(ArtifactKind, &'static str, &'static str)> {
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
