//! Black-box contract test for `sage_images::bmp_to_png`:
//! 1. 24-bit BGR and 32-bit zero-alpha BGRX Windows clipboard BMPs transcode to valid opaque PNGs
//!    accepted by `normalize_image`.
//! 2. Truncated/malformed BMP payloads fail closed.

use sage_acp_protocol::intent::ImageMediaType;
use sage_images::{PROMPT_IMAGE_BOUNDS, bmp_to_png, normalize_image};

fn make_bmp(bit_count: u16, pixel: &[u8]) -> Vec<u8> {
    let row_stride = (pixel.len() + 3) & !3;
    let file_size = (54 + row_stride) as u32;
    let mut buf = Vec::with_capacity(file_size as usize);
    buf.extend_from_slice(b"BM");
    buf.extend_from_slice(&file_size.to_le_bytes());
    buf.extend_from_slice(&[0u8; 4]);
    buf.extend_from_slice(&54u32.to_le_bytes());
    buf.extend_from_slice(&40u32.to_le_bytes());
    buf.extend_from_slice(&1i32.to_le_bytes());
    buf.extend_from_slice(&1i32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&bit_count.to_le_bytes());
    buf.extend_from_slice(&[0u8; 24]);
    buf.extend_from_slice(pixel);
    buf.resize(file_size as usize, 0);
    buf
}

#[test]
fn clipboard_bmp_transcodes_to_valid_png_and_rejects_malformed() {
    for (label, bmp) in [
        ("24bit-bgr", make_bmp(24, &[0x10, 0x80, 0xf0])),
        (
            "32bit-bgrx-zero-alpha",
            make_bmp(32, &[0x10, 0x80, 0xf0, 0x00]),
        ),
    ] {
        let png = bmp_to_png(&bmp).unwrap_or_else(|e| panic!("{label} failed: {e}"));
        assert!(
            png.starts_with(b"\x89PNG\r\n\x1a\n"),
            "{label} PNG signature"
        );
        let norm = normalize_image(ImageMediaType::Png, &png, PROMPT_IMAGE_BOUNDS)
            .unwrap_or_else(|e| panic!("{label} normalize failed: {e}"));
        assert_eq!(norm.media_type, ImageMediaType::Png);
    }

    for bad in [&b""[..], &b"NOT_A_BMP"[..], &make_bmp(24, &[1, 2, 3])[..40]] {
        assert!(bmp_to_png(bad).is_err());
    }
}
