//! Contract tests for header-only image and prefix-only media probing (#1419 / #1391).
//!
//! Contracts locked in:
//! 1. `probe_image_header` extracts upright dimensions, alpha, animation flags, and decoded
//!    RGBA8 byte estimates for PNG (static & APNG), JPEG (with EXIF orientation), WebP
//!    (VP8X alpha+animated & VP8L), GIF (static & multi-frame), and BMP from header-only
//!    prefixes without requiring full file payloads or pixel decoding.
//! 2. `probe_image_header` and `probe_media_prefix` reject zero dimensions, >8192px edges,
//!    >16 MiB declared totals, and corrupt headers with typed `InvalidRequest`/`ResourceLimit`.

use std::io::Cursor;

use sage_core::artifacts::{ArtifactKind, MAX_ARTIFACT_BLOB_BYTES};
use sage_core::error::AppError;
use sage_images::{ImageHeaderFormat, probe_image_header, probe_media_prefix};

const PNG_1X1_ALPHA: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

fn make_apng_header_prefix(w: u32, h: u32, frames: u32) -> Vec<u8> {
    let mut out = PNG_1X1_ALPHA[..33].to_vec();
    out[16..20].copy_from_slice(&w.to_be_bytes());
    out[20..24].copy_from_slice(&h.to_be_bytes());
    // acTL chunk (8 bytes data: num_frames, num_plays) + 4 dummy CRC bytes
    out.extend_from_slice(&8u32.to_be_bytes());
    out.extend_from_slice(b"acTL");
    out.extend_from_slice(&frames.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&[0u8; 4]);
    // Deliberately truncated before IDAT/IEND to prove zero pixel decode.
    out
}

fn make_webp_vp8x_header(w: u32, h: u32, alpha: bool, animated: bool) -> Vec<u8> {
    let mut out = vec![0u8; 30];
    out[0..4].copy_from_slice(b"RIFF");
    out[4..8].copy_from_slice(&22u32.to_le_bytes());
    out[8..12].copy_from_slice(b"WEBP");
    out[12..16].copy_from_slice(b"VP8X");
    out[16..20].copy_from_slice(&10u32.to_le_bytes());
    out[20] = (if alpha { 0x10 } else { 0 }) | (if animated { 0x02 } else { 0 });
    let wm = (w - 1).to_le_bytes();
    let hm = (h - 1).to_le_bytes();
    out[24..27].copy_from_slice(&wm[0..3]);
    out[27..30].copy_from_slice(&hm[0..3]);
    out
}

fn make_gif(w: u16, h: u16, frame_count: usize) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"GIF89a");
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&h.to_le_bytes());
    out.extend_from_slice(&[0x00, 0x00, 0x00]); // no GCT
    for _ in 0..frame_count {
        out.push(0x2C); // Image Descriptor
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&h.to_le_bytes());
        out.push(0x00); // no LCT
        out.push(0x02); // LZW min code size
        out.extend_from_slice(&[0x02, 0x44, 0x01, 0x00]); // 1 subblock + terminator
    }
    out.push(0x3B);
    out
}

fn make_bmp_header_only(w: i32, h: i32, bit_count: u16) -> Vec<u8> {
    let mut out = vec![0u8; 54];
    out[0..2].copy_from_slice(b"BM");
    out[10..14].copy_from_slice(&54u32.to_le_bytes());
    out[14..18].copy_from_slice(&40u32.to_le_bytes());
    out[18..22].copy_from_slice(&w.to_le_bytes());
    out[22..26].copy_from_slice(&h.to_le_bytes());
    out[26..28].copy_from_slice(&1u16.to_le_bytes());
    out[28..30].copy_from_slice(&bit_count.to_le_bytes());
    out
}

fn make_jpeg_with_exif_rotate90(w: u16, h: u16) -> Vec<u8> {
    let mut raw = Vec::new();
    let pixels = vec![128u8; usize::from(w) * usize::from(h) * 3];
    jpeg_encoder::Encoder::new(Cursor::new(&mut raw), 80)
        .encode(&pixels, w, h, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    // Inject minimal APP1 EXIF orientation = 6 (90 deg CW -> swaps w/h) right after SOI (FF D8).
    let exif_payload: [u8; 32] = [
        b'E', b'x', b'i', b'f', 0, 0, // Exif\0\0
        b'I', b'I', 0x2A, 0x00, // Little-endian TIFF header
        0x08, 0x00, 0x00, 0x00, // IFD0 offset = 8
        0x01, 0x00, // 1 entry
        0x12, 0x01, // Tag 0x0112 (Orientation)
        0x03, 0x00, // SHORT
        0x01, 0x00, 0x00, 0x00, // count = 1
        0x06, 0x00, 0x00, 0x00, // value = 6
        0x00, 0x00, 0x00, 0x00, // next IFD = 0
    ];
    let mut with_exif = Vec::with_capacity(raw.len() + exif_payload.len() + 4);
    with_exif.extend_from_slice(&raw[..2]); // FF D8
    with_exif.extend_from_slice(&[0xFF, 0xE1]);
    let seg_len = (exif_payload.len() + 2) as u16;
    with_exif.extend_from_slice(&seg_len.to_be_bytes());
    with_exif.extend_from_slice(&exif_payload);
    with_exif.extend_from_slice(&raw[2..]);
    with_exif
}

#[test]
fn header_only_probe_extracts_dimensions_animation_and_decoded_bytes_without_full_decode() {
    let apng = make_apng_header_prefix(320, 240, 12);
    let info = probe_image_header(&apng).unwrap();
    assert_eq!(info.format, ImageHeaderFormat::Png);
    assert_eq!((info.width, info.height), (320, 240));
    assert!(info.has_alpha);
    assert!(info.is_animated);
    assert_eq!(info.estimated_decoded_bytes, 320 * 240 * 4);

    let static_png = probe_image_header(&PNG_1X1_ALPHA[..33]).unwrap();
    assert_eq!(
        (static_png.width, static_png.height, static_png.is_animated),
        (1, 1, false)
    );

    let jpeg = make_jpeg_with_exif_rotate90(80, 40);
    // Truncate well after SOF/SOS headers to simulate a leading range read without full file.
    let sos_pos = jpeg
        .windows(2)
        .position(|w| w == [0xFF, 0xDA])
        .expect("JPEG SOS marker");
    let jpeg_prefix = &jpeg[..sos_pos + 2];
    let jpeg_info = probe_image_header(jpeg_prefix).unwrap();
    assert_eq!(jpeg_info.format, ImageHeaderFormat::Jpeg);
    assert_eq!((jpeg_info.width, jpeg_info.height), (40, 80));
    assert!(!jpeg_info.has_alpha && !jpeg_info.is_animated);

    let webp_anim = make_webp_vp8x_header(640, 480, true, true);
    let webp_info = probe_image_header(&webp_anim).unwrap();
    assert_eq!(webp_info.format, ImageHeaderFormat::Webp);
    assert_eq!((webp_info.width, webp_info.height), (640, 480));
    assert!(webp_info.has_alpha && webp_info.is_animated);

    let gif_static = probe_image_header(&make_gif(16, 16, 1)).unwrap();
    assert_eq!(
        (gif_static.format, gif_static.is_animated),
        (ImageHeaderFormat::Gif, false)
    );
    let gif_anim = probe_image_header(&make_gif(16, 16, 3)).unwrap();
    assert!(gif_anim.is_animated);

    let bmp = make_bmp_header_only(100, -50, 32);
    let bmp_info = probe_image_header(&bmp).unwrap();
    assert_eq!(bmp_info.format, ImageHeaderFormat::Bmp);
    assert_eq!(
        (bmp_info.width, bmp_info.height, bmp_info.has_alpha),
        (100, 50, true)
    );

    // Prefix-only media probe reports full declared total_bytes while reading only 64 bytes.
    let mp4_prefix = b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00";
    let mp4 = probe_media_prefix(mp4_prefix, 12 * 1024 * 1024, None).unwrap();
    assert_eq!(
        (mp4.kind, mp4.mime, mp4.ext, mp4.total_bytes),
        (ArtifactKind::Video, "video/mp4", "mp4", 12 * 1024 * 1024)
    );
    let png_prefix = probe_media_prefix(&apng, 4 * 1024 * 1024, None).unwrap();
    assert_eq!(
        (
            png_prefix.kind,
            png_prefix.width,
            png_prefix.height,
            png_prefix.is_animated
        ),
        (ArtifactKind::Image, Some(320), Some(240), true)
    );
}

#[test]
fn header_and_prefix_probes_reject_oversized_and_corrupt_inputs() {
    let oversized_png = make_apng_header_prefix(9000, 100, 1);
    assert!(matches!(
        probe_image_header(&oversized_png),
        Err(AppError::ResourceLimit(_))
    ));
    assert!(matches!(
        probe_media_prefix(&oversized_png, 1024, None),
        Err(AppError::ResourceLimit(_))
    ));
    assert!(matches!(
        probe_media_prefix(
            &PNG_1X1_ALPHA[..33],
            (MAX_ARTIFACT_BLOB_BYTES + 1) as u64,
            None
        ),
        Err(AppError::ResourceLimit(_))
    ));
    for bad in [
        b"".as_slice(),
        b"not-an-image",
        &make_apng_header_prefix(0, 10, 1),
        &make_bmp_header_only(0, 10, 24),
        b"\x89PNG\r\n\x1a\nshort",
    ] {
        assert!(matches!(
            probe_image_header(bad),
            Err(AppError::InvalidRequest(_))
        ));
    }
}
