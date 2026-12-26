use sage_core::error::AppResult;

use super::normalize::{Raster, downscale, encode_jpeg, png_bytes};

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
    let raster = Raster {
        width: src_w,
        height: src_h,
        pixels: bgra[..expected]
            .chunks_exact(4)
            .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], 255])
            .collect(),
    };
    let base_edge = target_long_edge.clamp(480, 1440);
    [
        (base_edge, 75),
        (base_edge, 58),
        ((base_edge * 3 / 4).max(480), 55),
    ]
    .into_iter()
    .find_map(|(edge, quality)| {
        encode_jpeg(&downscale(raster.clone(), edge), quality)
            .ok()
            .filter(|jpeg| jpeg.len() <= max_bytes)
    })
}
