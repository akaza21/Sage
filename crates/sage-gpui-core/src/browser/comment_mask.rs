//! Picked-element formatting, PNG IHDR inspection, and Rust screenshot masking (`Scope Cut 1`).

use gpui::{Image, ImageFormat, SvgRenderer};
use sage_browser::{ElementRect, ElementViewport, PageElement, admit_screenshot, mask_bgra_boxes};
use serde_json::Value;

pub(super) const CAPTURE_SAFE_NOTICE: &str = "Could not capture this area safely";
const MAX_CAPTURE_DIM: u32 = 1280;
const MAX_CAPTURE_PIXELS: u64 = 1_000_000;
const MAX_CAPTURE_BGRA_BYTES: usize = (MAX_CAPTURE_PIXELS as usize) * 4;

/// Converts a picked element into a concise, human-readable label (never a raw HTML tag like `pre`).
pub(super) fn readable_element_label(
    page: &PageElement,
    role: &str,
    name: &str,
    is_area: bool,
) -> String {
    if is_area {
        return format!(
            "Area screenshot ({}×{})",
            page.rect.width.round() as i64,
            page.rect.height.round() as i64
        );
    }
    if page.sensitive || page.controls {
        return "Form field (redacted)".to_owned();
    }
    let clean_text = page.text.split_whitespace().collect::<Vec<_>>().join(" ");
    if !clean_text.is_empty() {
        return truncate_label(&clean_text, 48);
    }
    let clean_name = name.trim();
    if !clean_name.is_empty() {
        return truncate_label(clean_name, 48);
    }
    human_role_label(role).to_owned()
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn human_role_label(role: &str) -> &'static str {
    match role.to_ascii_lowercase().as_str() {
        "a" | "link" => "Link",
        "button" => "Button",
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "heading" => "Heading",
        "img" | "image" | "svg" | "figure" | "canvas" => "Image",
        "pre" | "code" => "Code block",
        "p" | "paragraph" => "Paragraph",
        "li" | "listitem" => "List item",
        "ul" | "ol" | "list" => "List",
        "table" | "grid" | "tr" | "td" | "th" => "Table",
        "nav" | "navigation" => "Navigation",
        "header" | "banner" => "Header",
        "footer" | "contentinfo" => "Footer",
        "article" => "Article",
        "main" => "Main content",
        "section" | "region" => "Section",
        _ => "Page element",
    }
}

pub(super) fn parse_page_element(val: &Value) -> PageElement {
    let rect_v = &val["rect"];
    let vp_v = &val["viewport"];
    PageElement {
        selector: val["selector"].as_str().unwrap_or("element").to_owned(),
        positional: val["positional"].as_str().unwrap_or("element").to_owned(),
        text: val["text"].as_str().unwrap_or("").to_owned(),
        sensitive: val["sensitive"].as_bool().unwrap_or(true),
        controls: val["controls"].as_bool().unwrap_or(false),
        title: val["title"].as_str().unwrap_or("").to_owned(),
        rect: ElementRect {
            x: rect_v["x"].as_f64().unwrap_or(0.0),
            y: rect_v["y"].as_f64().unwrap_or(0.0),
            width: rect_v["width"].as_f64().unwrap_or(1.0).max(1.0),
            height: rect_v["height"].as_f64().unwrap_or(1.0).max(1.0),
        },
        viewport: ElementViewport {
            x: vp_v["x"].as_f64().unwrap_or(0.0).max(0.0),
            y: vp_v["y"].as_f64().unwrap_or(0.0).max(0.0),
            width: vp_v["width"].as_f64().unwrap_or(1.0).max(1.0),
            height: vp_v["height"].as_f64().unwrap_or(1.0).max(1.0),
            client_width: vp_v["clientWidth"].as_f64().unwrap_or(1.0).max(1.0),
            client_height: vp_v["clientHeight"].as_f64().unwrap_or(1.0).max(1.0),
            scale: vp_v["scale"].as_f64().unwrap_or(1.0).clamp(0.5, 4.0),
        },
    }
}

fn png_ihdr_dimensions(png: &[u8]) -> Option<(u32, u32)> {
    const SIG: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    if png.len() < 24 || png[..8] != SIG || &png[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(png[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(png[20..24].try_into().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

/// Applies opaque masking (when `mask_rects` is non-empty) and consistent size bounding across both
/// masked and unmasked captures (`W49-P3-3`), validating actual PNG pixel dimensions.
pub(super) fn finalize_capture_png(
    raw_png: Vec<u8>,
    mask_rects: &[(f64, f64, f64, f64)],
    css_size: (f64, f64),
    svg: &SvgRenderer,
) -> Result<Vec<u8>, String> {
    if mask_rects.is_empty()
        && let Some((w, h)) = png_ihdr_dimensions(&raw_png)
        && w <= MAX_CAPTURE_DIM
        && h <= MAX_CAPTURE_DIM
        && u64::from(w) * u64::from(h) <= MAX_CAPTURE_PIXELS
        && admit_screenshot(w, h, raw_png.len()).is_ok()
    {
        return Ok(raw_png);
    }
    let img_data = Image::from_bytes(ImageFormat::Png, raw_png)
        .to_image_data(svg.clone())
        .map_err(|e| e.to_string())?;
    let sz = img_data.size(0);
    let (w, h) = (u32::from(sz.width), u32::from(sz.height));
    let mut bgra = img_data
        .as_bytes(0)
        .ok_or_else(|| "Missing decoded PNG pixels".to_owned())?
        .to_vec();
    if !mask_rects.is_empty() {
        mask_bgra_boxes(&mut bgra, w, h, mask_rects, css_size);
    }
    let (ow, oh, encoded_bgra) =
        if bgra.len() > MAX_CAPTURE_BGRA_BYTES || w > MAX_CAPTURE_DIM || h > MAX_CAPTURE_DIM {
            let byte_scale = ((MAX_CAPTURE_BGRA_BYTES as f64) / (bgra.len().max(1) as f64)).sqrt();
            let dim_scale = (f64::from(MAX_CAPTURE_DIM) / f64::from(w.max(1)))
                .min(f64::from(MAX_CAPTURE_DIM) / f64::from(h.max(1)))
                .min(1.0);
            let scale = byte_scale.min(dim_scale).min(1.0);
            let (tw, th) = (
                ((f64::from(w) * scale).floor() as u32).max(1),
                ((f64::from(h) * scale).floor() as u32).max(1),
            );
            (tw, th, downsample_bgra(&bgra, w, h, tw, th))
        } else {
            (w, h, bgra)
        };
    let png = sage_workbench_store::encode_bgra_png(ow, oh, &encoded_bgra)
        .map_err(|error| error.to_string())?;
    admit_screenshot(ow, oh, png.len()).map_err(|e| format!("{e:?}"))?;
    Ok(png)
}

/// Shared box-averaging BGRA downsampler used by masked PNG capture and tab thumbnails.
pub(crate) fn downsample_bgra(src: &[u8], sw: u32, sh: u32, tw: u32, th: u32) -> Vec<u8> {
    let mut out = vec![0u8; (tw as usize) * (th as usize) * 4];
    for y in 0..th {
        let sy0 = ((u64::from(y) * u64::from(sh)) / u64::from(th)) as usize;
        let sy1 = (((u64::from(y + 1) * u64::from(sh)) / u64::from(th)) as usize)
            .max(sy0 + 1)
            .min(sh as usize);
        for x in 0..tw {
            let sx0 = ((u64::from(x) * u64::from(sw)) / u64::from(tw)) as usize;
            let sx1 = (((u64::from(x + 1) * u64::from(sw)) / u64::from(tw)) as usize)
                .max(sx0 + 1)
                .min(sw as usize);
            let (mut b, mut g, mut r, mut a, mut n) = (0u64, 0u64, 0u64, 0u64, 0u64);
            for sy in sy0..sy1 {
                let row = sy * (sw as usize) * 4;
                for sx in sx0..sx1 {
                    let off = row + sx * 4;
                    b += u64::from(src[off]);
                    g += u64::from(src[off + 1]);
                    r += u64::from(src[off + 2]);
                    a += u64::from(src[off + 3]);
                    n += 1;
                }
            }
            let d = (y as usize * tw as usize + x as usize) * 4;
            out[d] = (b / n) as u8;
            out[d + 1] = (g / n) as u8;
            out[d + 2] = (r / n) as u8;
            out[d + 3] = (a / n) as u8;
        }
    }
    out
}
