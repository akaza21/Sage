use base64::{Engine, engine::general_purpose::STANDARD};

use crate::{BrowserFailure, BrowserResult, admit_screenshot, validate_result};

pub(crate) fn capture_png_with_fallback<T>(
    mut attempt: impl FnMut(f64) -> Result<T, BrowserFailure>,
) -> Result<T, BrowserFailure> {
    for scale in [1.0, 0.75] {
        match attempt(scale) {
            Err(BrowserFailure::Capacity) => {}
            result => return result,
        }
    }
    attempt(0.5)
}

pub(crate) fn png_size(png_base64: &str) -> Option<(u32, u32)> {
    image_size(&STANDARD.decode(png_base64.get(..32)?).ok()?)
}

fn image_size(png: &[u8]) -> Option<(u32, u32)> {
    let size = png.strip_prefix(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR")?;
    let (width, rest) = size.split_first_chunk()?;
    let (height, _) = rest.split_first_chunk()?;
    Some((u32::from_be_bytes(*width), u32::from_be_bytes(*height)))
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
    let (width, height) = image_size(&bytes)
        .filter(|_| STANDARD.encode(&bytes) == png_base64)
        .ok_or(BrowserFailure::InvalidRequest)?;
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
