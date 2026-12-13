//! Bounded uncompressed 24/32-bit BMP -> PNG transcoding for OS clipboard images
//! (e.g. Windows `CF_DIB` screenshots converted to BMP by GPUI's clipboard reader).

use std::io::Cursor;

use sage_core::error::{AppError, AppResult};
use sage_core::limits::{IMAGE_UPLOAD_BYTES, IMAGE_UPLOAD_EDGE_PX, IMAGE_UPLOAD_PIXELS};

fn bad_bmp(msg: &'static str) -> AppError {
    AppError::InvalidRequest(msg.into())
}

/// Decodes a bounded uncompressed 24-bit or 32-bit BMP (`BI_RGB` / `BI_BITFIELDS`)
/// and encodes it losslessly as RGBA8 PNG bytes.
pub fn bmp_to_png(bmp: &[u8]) -> AppResult<Vec<u8>> {
    if bmp.len() < 54 || &bmp[0..2] != b"BM" {
        return Err(bad_bmp("clipboard BMP header is invalid or truncated"));
    }
    if bmp.len() > IMAGE_UPLOAD_BYTES.saturating_mul(4) {
        return Err(bad_bmp("clipboard BMP exceeds bounded size limit"));
    }
    let pixel_offset = u32::from_le_bytes([bmp[10], bmp[11], bmp[12], bmp[13]]) as usize;
    let header_size = u32::from_le_bytes([bmp[14], bmp[15], bmp[16], bmp[17]]);
    if header_size < 40 {
        return Err(bad_bmp("unsupported clipboard BMP header size"));
    }
    let width_i = i32::from_le_bytes([bmp[18], bmp[19], bmp[20], bmp[21]]);
    let height_i = i32::from_le_bytes([bmp[22], bmp[23], bmp[24], bmp[25]]);
    let planes = u16::from_le_bytes([bmp[26], bmp[27]]);
    let bit_count = u16::from_le_bytes([bmp[28], bmp[29]]);
    let compression = u32::from_le_bytes([bmp[30], bmp[31], bmp[32], bmp[33]]);
    if width_i <= 0 || height_i == 0 || planes != 1 {
        return Err(bad_bmp("clipboard BMP has invalid dimensions"));
    }
    let width = width_i as u32;
    let top_down = height_i < 0;
    let height = height_i.unsigned_abs();
    let pixels_total = u64::from(width).saturating_mul(u64::from(height));
    if width > IMAGE_UPLOAD_EDGE_PX
        || height > IMAGE_UPLOAD_EDGE_PX
        || pixels_total > IMAGE_UPLOAD_PIXELS
    {
        return Err(bad_bmp("clipboard image dimensions exceed upload bounds"));
    }
    let bytes_per_pixel: usize = match (bit_count, compression) {
        (24, 0) => 3,
        (32, 0 | 3) => 4,
        _ => return Err(bad_bmp("unsupported clipboard BMP pixel format")),
    };
    let row_unpadded = (width as usize)
        .checked_mul(bytes_per_pixel)
        .ok_or_else(|| bad_bmp("clipboard BMP row stride overflow"))?;
    let row_stride = (row_unpadded + 3) & !3;
    let required = pixel_offset
        .checked_add(
            row_stride
                .checked_mul(height as usize)
                .ok_or_else(|| bad_bmp("clipboard BMP byte length overflow"))?,
        )
        .ok_or_else(|| bad_bmp("clipboard BMP offset overflow"))?;
    if bmp.len() < required {
        return Err(bad_bmp("clipboard BMP pixel payload is truncated"));
    }

    let rgba_len = (pixels_total as usize)
        .checked_mul(4)
        .ok_or_else(|| bad_bmp("clipboard RGBA buffer overflow"))?;
    let mut rgba = vec![0u8; rgba_len];
    let mut any_nonzero_alpha = bytes_per_pixel == 3;
    for y in 0..height as usize {
        let src_row_idx = if top_down {
            y
        } else {
            (height as usize - 1) - y
        };
        let src_start = pixel_offset + src_row_idx * row_stride;
        let dst_start = y * (width as usize) * 4;
        for x in 0..width as usize {
            let s = src_start + x * bytes_per_pixel;
            let d = dst_start + x * 4;
            rgba[d] = bmp[s + 2];
            rgba[d + 1] = bmp[s + 1];
            rgba[d + 2] = bmp[s];
            let a = if bytes_per_pixel == 4 {
                bmp[s + 3]
            } else {
                255
            };
            if a != 0 {
                any_nonzero_alpha = true;
            }
            rgba[d + 3] = a;
        }
    }
    // Windows GDI CF_DIB 32-bit screenshots commonly leave the alpha byte zeroed (BGRX).
    if !any_nonzero_alpha {
        for px in rgba.chunks_exact_mut(4) {
            px[3] = 255;
        }
    }

    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(Cursor::new(&mut out), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|_| bad_bmp("failed to initialize PNG encoder for clipboard image"))?;
    writer
        .write_image_data(&rgba)
        .map_err(|_| bad_bmp("failed to encode clipboard image as PNG"))?;
    drop(writer);
    Ok(out)
}
