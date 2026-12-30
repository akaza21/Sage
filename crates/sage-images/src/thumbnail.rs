use sage_acp_protocol::intent::ImageMediaType;
use sage_core::error::AppResult;

use super::normalize::{Bounds, Raster, downscale, normalize, png_bytes};

pub fn encode_bgra_png(width: u32, height: u32, bgra: &[u8]) -> AppResult<Vec<u8>> {
    let rgba = bgra
        .chunks_exact(4)
        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], pixel[3]])
        .collect::<Vec<_>>();
    png_bytes(
        (width, height),
        png::ColorType::Rgba,
        &rgba,
        png::Compression::Fast,
    )
}

pub fn encode_bgra_thumbnail_png(
    width: u32,
    height: u32,
    bgra: &[u8],
    max_edge: u32,
) -> AppResult<Vec<u8>> {
    let rgba = bgra
        .chunks_exact(4)
        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], pixel[3]])
        .collect::<Vec<_>>();
    let scaled = downscale(
        Raster {
            width,
            height,
            pixels: rgba,
        },
        max_edge.max(32),
    );
    png_bytes(
        (scaled.width, scaled.height),
        png::ColorType::Rgba,
        &scaled.pixels,
        png::Compression::Fast,
    )
}

pub fn encode_image_thumbnail(bytes: &[u8], max_edge: u32) -> Option<(bool, Vec<u8>)> {
    let media_type = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        ImageMediaType::Png
    } else if bytes.starts_with(b"\xFF\xD8\xFF") {
        ImageMediaType::Jpeg
    } else {
        return None;
    };
    let bounds = Bounds {
        edge: max_edge.max(32),
        bytes: 512 * 1024,
        png_bytes: 512 * 1024,
        upright: true,
    };
    let out = normalize(media_type, bytes, bounds).ok()?;
    Some((out.media_type == ImageMediaType::Png, out.bytes))
}

/// Downscales an already-decoded BGRA8 framebuffer to fit within `max_edge` and encodes it as a
/// baseline JPEG strictly `<= max_bytes` (stepping quality down before returning `None`).
pub fn encode_bgra_snapshot_jpeg(
    bgra: &[u8],
    src_w: u32,
    src_h: u32,
    target_long_edge: u32,
    max_bytes: usize,
) -> Option<Vec<u8>> {
    let expected = (src_w as usize)
        .checked_mul(src_h as usize)?
        .checked_mul(4)?;
    if src_w == 0 || src_h == 0 || bgra.len() < expected || max_bytes < 1024 {
        return None;
    }
    let mut rgba = Vec::with_capacity(expected);
    for px in bgra[..expected].chunks_exact(4) {
        rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
    }
    let base_edge = target_long_edge.clamp(480, 1440);
    for (edge, quality) in [
        (base_edge, 75u8),
        (base_edge, 58u8),
        ((base_edge * 3 / 4).max(480), 55u8),
    ] {
        let scaled = downscale(
            Raster {
                width: src_w,
                height: src_h,
                pixels: rgba.clone(),
            },
            edge,
        );
        let mut rgb = Vec::with_capacity((scaled.width * scaled.height * 3) as usize);
        for px in scaled.pixels.chunks_exact(4) {
            rgb.extend_from_slice(&px[..3]);
        }
        let mut out = Vec::new();
        let enc = jpeg_encoder::Encoder::new(&mut out, quality);
        if enc
            .encode(
                &rgb,
                u16::try_from(scaled.width).ok()?,
                u16::try_from(scaled.height).ok()?,
                jpeg_encoder::ColorType::Rgb,
            )
            .is_ok()
            && !out.is_empty()
            && out.len() <= max_bytes
        {
            return Some(out);
        }
    }
    None
}
