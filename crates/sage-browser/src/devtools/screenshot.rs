use base64::{Engine, engine::general_purpose::STANDARD};

use crate::{BrowserFailure, BrowserResult, admit_screenshot, validate_result};

pub(crate) fn capture_png_with_fallback<T>(
    mut attempt: impl FnMut(f64) -> Result<T, BrowserFailure>,
) -> Result<T, BrowserFailure> {
    for scale in [1.0, 0.75, 0.5] {
        match attempt(scale) {
            Err(BrowserFailure::Capacity) if scale != 0.5 => continue,
            result => return result,
        }
    }
    Err(BrowserFailure::Capacity)
}

pub(crate) fn png_size(png_base64: &str) -> Option<(u32, u32)> {
    let header = STANDARD.decode(png_base64.get(..32)?).ok()?;
    if !header.starts_with(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR") {
        return None;
    }
    let width = u32::from_be_bytes(header[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(header[20..24].try_into().ok()?);
    Some((width, height))
}

pub(crate) fn fit_factor(width: u32, height: u32) -> Option<f64> {
    let limits = sage_core::limits::BROWSER_LIMITS;
    let (width, height) = (f64::from(width.max(1)), f64::from(height.max(1)));
    let fit = (f64::from(limits.screenshot_width) / width)
        .min(f64::from(limits.screenshot_height) / height)
        .min((limits.screenshot_pixels as f64 / (width * height)).sqrt());
    (fit < 1.0).then(|| (fit * 1000.0).floor() / 1000.0)
}

pub(crate) fn admit_png(png_base64: &str) -> Result<(u32, u32), BrowserFailure> {
    if png_base64.len() > sage_core::limits::BROWSER_LIMITS.screenshot_bytes {
        return Err(BrowserFailure::Capacity);
    }
    let bytes = STANDARD
        .decode(png_base64)
        .map_err(|_| BrowserFailure::InvalidRequest)?;
    if STANDARD.encode(&bytes) != png_base64
        || !bytes.starts_with(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR")
        || bytes.len() < 24
    {
        return Err(BrowserFailure::InvalidRequest);
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    admit_screenshot(width, height, png_base64.len())?;
    Ok((width, height))
}

pub(crate) fn admit_jpeg(width: u32, height: u32, jpeg_base64: &str) -> Result<(), BrowserFailure> {
    if !jpeg_base64.starts_with("/9j/")
        || !jpeg_base64.len().is_multiple_of(4)
        || !jpeg_base64
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'='))
    {
        return Err(BrowserFailure::InvalidRequest);
    }
    validate_result(&BrowserResult::Screenshot {
        width,
        height,
        jpeg_base64: jpeg_base64.to_owned(),
    })
}
