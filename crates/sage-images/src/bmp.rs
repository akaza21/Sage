//! Bounded uncompressed 24/32-bit BMP -> PNG transcoding for OS clipboard images
//! (e.g. Windows `CF_DIB` screenshots converted to BMP by GPUI's clipboard reader).

use sage_core::error::AppResult;
use sage_core::limits::{IMAGE_UPLOAD_BYTES, IMAGE_UPLOAD_EDGE_PX, IMAGE_UPLOAD_PIXELS};

use crate::normalize::{invalid, png_bytes};

/// Decodes a bounded uncompressed 24-bit or 32-bit BMP (`BI_RGB` / `BI_BITFIELDS`)
/// and encodes it losslessly as RGBA8 PNG bytes.
pub fn bmp_to_png(bmp: &[u8]) -> AppResult<Vec<u8>> {
    if bmp.len() < 54 || !bmp.starts_with(b"BM") {
        return Err(invalid("clipboard BMP header is invalid or truncated"));
    }
    if bmp.len() > IMAGE_UPLOAD_BYTES * 4 {
        return Err(invalid("clipboard BMP exceeds bounded size limit"));
    }
    let word = |at: usize| u32::from_le_bytes([bmp[at], bmp[at + 1], bmp[at + 2], bmp[at + 3]]);
    let pixel_offset = word(10) as usize;
    if word(14) < 40 {
        return Err(invalid("unsupported clipboard BMP header size"));
    }
    let (width, signed_height) = (word(18), word(22) as i32);
    let (planes, bit_count) = (word(26) & 0xffff, word(26) >> 16);
    let compression = word(30);
    if width as i32 <= 0 || signed_height == 0 || planes != 1 {
        return Err(invalid("clipboard BMP has invalid dimensions"));
    }
    let height = signed_height.unsigned_abs();
    if width > IMAGE_UPLOAD_EDGE_PX
        || height > IMAGE_UPLOAD_EDGE_PX
        || u64::from(width) * u64::from(height) > IMAGE_UPLOAD_PIXELS
    {
        return Err(invalid("clipboard image dimensions exceed upload bounds"));
    }
    let bytes_per_pixel = match (bit_count, compression) {
        (24, 0) => 3,
        (32, 0 | 3) => 4,
        _ => return Err(invalid("unsupported clipboard BMP pixel format")),
    };
    let row_bytes = width as usize * bytes_per_pixel;
    let row_stride = row_bytes.next_multiple_of(4);
    let rows = bmp
        .get(pixel_offset..)
        .and_then(|pixels| pixels.get(..row_stride * height as usize))
        .ok_or_else(|| invalid("clipboard BMP pixel payload is truncated"))?
        .chunks_exact(row_stride);

    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    let mut push_row = |row: &[u8]| {
        for pixel in row[..row_bytes].chunks_exact(bytes_per_pixel) {
            let alpha = pixel.get(3).copied().unwrap_or(255);
            rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], alpha]);
        }
    };
    if signed_height < 0 {
        rows.for_each(&mut push_row);
    } else {
        rows.rev().for_each(&mut push_row);
    }
    // Windows GDI CF_DIB 32-bit screenshots commonly leave the alpha byte zeroed (BGRX).
    if rgba.chunks_exact(4).all(|pixel| pixel[3] == 0) {
        for pixel in rgba.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
    }
    png_bytes(
        (width, height),
        png::ColorType::Rgba,
        &rgba,
        png::Compression::Fast,
    )
}
