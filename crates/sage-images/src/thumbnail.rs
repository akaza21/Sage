//! The square chip thumbnail the store keeps for each attached image.
use sage_acp_protocol::intent::ImageMediaType;
use sage_core::error::AppResult;

use super::normalize::{Raster, decode, downscale, encode_png, header, orient};

/// A square, upright PNG of the image's centre, `edge` px on a side (or the
/// short side, if smaller), for an attachment chip.
pub(crate) fn square_thumbnail(
    media_type: ImageMediaType,
    bytes: &[u8],
    edge: u32,
) -> AppResult<Vec<u8>> {
    let orientation = header(media_type, bytes)?.orientation;
    // The centre square is the same pixels in either orientation, so it is
    // cropped and shrunk before the (smaller) result is turned upright.
    let raster = orient(
        downscale(crop_square(decode(media_type, bytes)?), edge),
        orientation,
    );
    let opaque = raster.pixels.chunks_exact(4).all(|pixel| pixel[3] == 255);
    encode_png(&raster, opaque)
}

/// The centre square of `raster`, compacted in place.
fn crop_square(mut raster: Raster) -> Raster {
    let side = raster.width.min(raster.height) as usize;
    let (width, height) = (raster.width as usize, raster.height as usize);
    let (left, top) = ((width - side) / 2, (height - side) / 2);
    for row in 0..side {
        let start = ((top + row) * width + left) * 4;
        raster
            .pixels
            .copy_within(start..start + side * 4, row * side * 4);
    }
    raster.pixels.truncate(side * side * 4);
    Raster {
        width: side as u32,
        height: side as u32,
        pixels: raster.pixels,
    }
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
