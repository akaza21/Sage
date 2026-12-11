use super::*;
use crate::thumbnail::square_thumbnail;

fn png_of(
    width: u32,
    height: u32,
    color: png::ColorType,
    depth: png::BitDepth,
    data: &[u8],
) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(color);
        encoder.set_depth(depth);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(data)
            .unwrap();
    }
    bytes
}

fn photo(width: u32, height: u32) -> Vec<u8> {
    let mut state = 0x9e37_79b9_u32;
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 3);
    for y in 0..height {
        for x in 0..width {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let grain = (state % 6) as u8;
            pixels.extend_from_slice(&[
                ((x * 200 / width) as u8).saturating_add(grain),
                ((y * 200 / height) as u8).saturating_add(grain),
                (((x + y) * 100 / (width + height)) as u8).saturating_add(grain),
            ]);
        }
    }
    pixels
}

fn decoded(image: &Normalized) -> Raster {
    decode(image.media_type, &image.bytes).unwrap()
}

fn pixel(raster: &Raster, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * raster.width + x) * 4) as usize;
    raster.pixels[at..at + 4].try_into().unwrap()
}

fn oriented_jpeg(width: u16, height: u16, orientation: u8) -> Vec<u8> {
    let mut tiff = b"II*\0".to_vec();
    tiff.extend_from_slice(&8_u32.to_le_bytes());
    tiff.extend_from_slice(&1_u16.to_le_bytes());
    tiff.extend_from_slice(&0x0112_u16.to_le_bytes());
    tiff.extend_from_slice(&3_u16.to_le_bytes());
    tiff.extend_from_slice(&1_u32.to_le_bytes());
    tiff.extend_from_slice(&[orientation, 0, 0, 0]);
    tiff.extend_from_slice(&0_u32.to_le_bytes());
    let rgb = (0..height)
        .flat_map(|_| {
            (0..width).map(move |x| {
                if x < width / 2 {
                    [220, 20, 20]
                } else {
                    [20, 20, 220]
                }
            })
        })
        .flatten()
        .collect::<Vec<_>>();
    let mut bytes = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut bytes, 90);
    encoder.add_exif_metadata(&tiff).unwrap();
    encoder
        .encode(&rgb, width, height, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    bytes
}

#[test]
fn exif_orientation_and_downscale_bounds_contract() {
    let jpeg = oriented_jpeg(3000, 1000, 6);
    for bounds in [STORED, PROMPT] {
        let image = normalize(ImageMediaType::Jpeg, &jpeg, bounds).unwrap();
        let raster = decoded(&image);
        let long = 3000.min(bounds.edge);
        assert_eq!(
            (raster.width, raster.height),
            ((1000 * long).div_ceil(3000), long)
        );
        let top = pixel(&raster, raster.width / 2, raster.height / 4);
        let bottom = pixel(&raster, raster.width / 2, raster.height * 3 / 4);
        assert!(top[0] > 150 && top[2] < 100, "{top:?}");
        assert!(bottom[2] > 150 && bottom[0] < 100, "{bottom:?}");
    }

    let photo_png = png_of(
        3000,
        2000,
        png::ColorType::Rgb,
        png::BitDepth::Eight,
        &photo(3000, 2000),
    );
    let prompt_photo = normalize(ImageMediaType::Png, &photo_png, PROMPT).unwrap();
    assert_eq!(prompt_photo.media_type, ImageMediaType::Jpeg);
    assert!(prompt_photo.bytes.len() <= PROMPT_IMAGE_TOTAL_BYTES);
    assert_eq!(prompt_photo.bytes.capacity(), prompt_photo.bytes.len());
    let raster = decoded(&prompt_photo);
    assert_eq!((raster.width, raster.height), (1568, 1046));

    let screenshot = crate::screenshot_png(3840, 2160);
    let prompt_shot = normalize(ImageMediaType::Png, &screenshot, PROMPT).unwrap();
    assert_eq!(prompt_shot.media_type, ImageMediaType::Png);
    assert!(prompt_shot.bytes.len() <= PROMPT_IMAGE_PNG_BYTES);
}

#[test]
fn rejects_animated_oversized_and_truncated_png_headers_before_decode() {
    let mut anim = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut anim, 3000, 10);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_animated(1, 0).unwrap();
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&vec![0; 3000 * 10 * 3])
            .unwrap();
    }
    assert!(
        normalize(ImageMediaType::Png, &anim, PROMPT)
            .unwrap_err()
            .to_string()
            .contains("animated PNG")
    );

    let header_only = |width: u32, height: u32| {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
        bytes
    };
    for (w, h) in [(9000, 10), (5000, 5000)] {
        let msg = normalize(ImageMediaType::Png, &header_only(w, h), PROMPT)
            .unwrap_err()
            .to_string();
        assert!(
            msg.contains(&format!("{w}x{h} px")) && msg.contains("8192 px"),
            "{msg}"
        );
    }
    assert!(
        normalize(ImageMediaType::Png, &header_only(100, 100)[..20], PROMPT)
            .unwrap_err()
            .to_string()
            .contains("corrupt or truncated")
    );
}

#[test]
fn thumbnail_crops_upright_centre_square_without_upscaling() {
    let thirds: Vec<u8> = (0..100)
        .flat_map(|_| {
            (0..300).map(|x| match x / 100 {
                0 => [255, 0, 0],
                1 => [0, 255, 0],
                _ => [0, 0, 255],
            })
        })
        .flatten()
        .collect();
    let wide = png_of(300, 100, png::ColorType::Rgb, png::BitDepth::Eight, &thirds);
    let thumb = decode(
        ImageMediaType::Png,
        &square_thumbnail(ImageMediaType::Png, &wide, 48).unwrap(),
    )
    .unwrap();
    assert_eq!((thumb.width, thumb.height), (48, 48));
    assert_eq!(pixel(&thumb, 0, 0), [0, 255, 0, 255]);
    assert_eq!(pixel(&thumb, 47, 47), [0, 255, 0, 255]);

    let small = png_of(
        10,
        4,
        png::ColorType::Rgba,
        png::BitDepth::Eight,
        &[128; 10 * 4 * 4],
    );
    let small_thumb = decode(
        ImageMediaType::Png,
        &square_thumbnail(ImageMediaType::Png, &small, 48).unwrap(),
    )
    .unwrap();
    assert_eq!((small_thumb.width, small_thumb.height), (4, 4));
}
