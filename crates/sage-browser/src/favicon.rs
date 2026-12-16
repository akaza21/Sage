use base64::{Engine, engine::general_purpose::STANDARD};

pub const MAX_FAVICON_BYTES: usize = 32 * 1024;
const MAX_FAVICON_DIM_PX: u32 = 64;

/// Validates a bounded PNG favicon (45..=32 KiB, valid IHDR/IEND, dimensions 1..=64 px).
pub fn admit_favicon_png(bytes: &[u8]) -> Option<&[u8]> {
    if bytes.len() < 45 || bytes.len() > MAX_FAVICON_BYTES {
        return None;
    }
    if &bytes[..8] != b"\x89PNG\r\n\x1a\n"
        || &bytes[8..16] != b"\0\0\0\rIHDR"
        || &bytes[bytes.len() - 12..] != b"\0\0\0\0IEND\xaeB`\x82"
    {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    if width == 0 || height == 0 || width > MAX_FAVICON_DIM_PX || height > MAX_FAVICON_DIM_PX {
        return None;
    }
    Some(bytes)
}

pub fn admitted_data_url(bytes: &[u8]) -> Option<String> {
    let valid = admit_favicon_png(bytes)?;
    Some(format!("data:image/png;base64,{}", STANDARD.encode(valid)))
}
