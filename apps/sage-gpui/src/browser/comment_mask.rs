//! Pure CDP DOM sensitive-node collection (`DOM.getFlattenedDocument { pierce: true }`),
//! quad geometry, and opaque Rust PNG masking (`P2-4`, `P2-5`).

use std::collections::{HashMap, HashSet};

use gpui::{Image, ImageFormat, SvgRenderer};
use sage_browser::{ElementRect, ElementViewport, PageElement};
use serde_json::Value;

pub(super) const CAPTURE_SAFE_NOTICE: &str = "Couldn't capture this area safely";
const MAX_MASK_NODES: usize = 256;
const MAX_MASKED_BGRA_BYTES: usize = 1_850_000;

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

pub(super) fn rect_visible_in_viewport(r: (f64, f64, f64, f64), vp_w: f64, vp_h: f64) -> bool {
    r.2 >= 1.0 && r.3 >= 1.0 && r.0 + r.2 > 0.0 && r.1 + r.3 > 0.0 && r.0 < vp_w && r.1 < vp_h
}

pub(super) fn quad_to_rect(quad: &[Value]) -> Option<(f64, f64, f64, f64)> {
    if quad.len() < 8 {
        return None;
    }
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for pair in quad[..8].chunks_exact(2) {
        let (x, y) = (pair[0].as_f64()?, pair[1].as_f64()?);
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    let (w, h) = (max_x - min_x, max_y - min_y);
    (w >= 1.0 && h >= 1.0).then_some((min_x, min_y, w, h))
}

/// Collects `backendNodeId`s for every sensitive element (form inputs, contenteditable, credential
/// autocomplete, iframes/objects/embeds) across open and closed shadow roots, plus every shadow
/// host containing such a node (`P2-4`, `P2-5`).
pub(super) fn find_sensitive_backend_ids(nodes: &[Value]) -> Vec<i64> {
    let mut parent_of: HashMap<i64, i64> = HashMap::with_capacity(nodes.len());
    let mut bnid_of: HashMap<i64, i64> = HashMap::with_capacity(nodes.len());
    let mut shadow_host_of: HashMap<i64, i64> = HashMap::new();
    for n in nodes {
        if let (Some(nid), Some(pid)) = (n["nodeId"].as_i64(), n["parentId"].as_i64()) {
            parent_of.insert(nid, pid);
        }
        if let (Some(nid), Some(bnid)) = (n["nodeId"].as_i64(), n["backendNodeId"].as_i64()) {
            bnid_of.insert(nid, bnid);
        }
        if let (Some(host_bnid), Some(roots)) =
            (n["backendNodeId"].as_i64(), n["shadowRoots"].as_array())
        {
            for root in roots {
                if let Some(rnid) = root["nodeId"].as_i64() {
                    shadow_host_of.insert(rnid, host_bnid);
                }
            }
        }
    }
    for n in nodes {
        if n["shadowRootType"].is_string()
            && let (Some(rnid), Some(pid)) = (n["nodeId"].as_i64(), n["parentId"].as_i64())
            && let Some(&host_bnid) = bnid_of.get(&pid)
        {
            shadow_host_of.insert(rnid, host_bnid);
        }
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for n in nodes {
        if out.len() >= MAX_MASK_NODES {
            break;
        }
        if !is_sensitive_cdp_node(n) {
            continue;
        }
        if let Some(bnid) = n["backendNodeId"].as_i64()
            && seen.insert(bnid)
        {
            out.push(bnid);
        }
        let mut cur = n["parentId"].as_i64();
        for _ in 0..128 {
            let Some(id) = cur else { break };
            if let Some(&host_bnid) = shadow_host_of.get(&id)
                && seen.insert(host_bnid)
                && out.len() < MAX_MASK_NODES
            {
                out.push(host_bnid);
            }
            cur = parent_of.get(&id).copied();
        }
    }
    out
}

fn is_sensitive_cdp_node(n: &Value) -> bool {
    let tag = n["localName"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| n["nodeName"].as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let attrs = n["attributes"].as_array();
    let attr = |name: &str| -> Option<String> {
        attrs?
            .chunks_exact(2)
            .find(|p| p[0].as_str().is_some_and(|k| k.eq_ignore_ascii_case(name)))
            .and_then(|p| p[1].as_str())
            .map(str::to_ascii_lowercase)
    };
    if tag == "input" && attr("type").as_deref() == Some("hidden") {
        return false;
    }
    matches!(
        tag.as_str(),
        "input" | "textarea" | "select" | "iframe" | "frame" | "object" | "embed"
    ) || attr("contenteditable")
        .is_some_and(|v| v.is_empty() || v == "true" || v == "plaintext-only")
        || attr("autocomplete")
            .is_some_and(|v| v.contains("password") || v.contains("cc-") || v.contains("one-time"))
}

/// Paints opaque solid dark boxes over `mask_rects` (clip-local CSS px) inside a PNG in Rust (`P2-4`).
pub(super) fn mask_png_boxes_in_rust(
    raw_png: &[u8],
    mask_rects: &[(f64, f64, f64, f64)],
    css_size: (f64, f64),
    svg: &SvgRenderer,
) -> Result<(u32, u32, Vec<u8>), String> {
    let img_data = Image::from_bytes(ImageFormat::Png, raw_png.to_vec())
        .to_image_data(svg.clone())
        .map_err(|e| e.to_string())?;
    let sz = img_data.size(0);
    let (w, h) = (u32::from(sz.width), u32::from(sz.height));
    let sx = f64::from(w) / css_size.0.max(1.0);
    let sy = f64::from(h) / css_size.1.max(1.0);
    let mut bgra = img_data
        .as_bytes(0)
        .ok_or_else(|| "Missing decoded PNG pixels".to_owned())?
        .to_vec();
    for &(rx, ry, rw, rh) in mask_rects {
        let x0 = ((rx * sx).floor().max(0.0) as u32).min(w);
        let y0 = ((ry * sy).floor().max(0.0) as u32).min(h);
        let x1 = (((rx + rw) * sx).ceil().max(0.0) as u32).min(w);
        let y1 = (((ry + rh) * sy).ceil().max(0.0) as u32).min(h);
        for y in y0..y1 {
            let row = (y as usize) * (w as usize) * 4;
            for x in x0..x1 {
                bgra[row + (x as usize) * 4..row + (x as usize) * 4 + 4]
                    .copy_from_slice(&[0x1b, 0x18, 0x18, 0xff]);
            }
        }
    }
    let (ow, oh, encoded_bgra) = if bgra.len() > MAX_MASKED_BGRA_BYTES {
        let scale = ((MAX_MASKED_BGRA_BYTES as f64) / (bgra.len() as f64)).sqrt();
        let (tw, th) = (
            ((f64::from(w) * scale).floor() as u32).max(1),
            ((f64::from(h) * scale).floor() as u32).max(1),
        );
        (tw, th, downsample_bgra(&bgra, w, h, tw, th))
    } else {
        (w, h, bgra)
    };
    let png = crate::mermaid::encode_bgra_png(ow, oh, &encoded_bgra)?;
    Ok((ow, oh, png))
}

/// Shared box-averaging BGRA downsampler used by masked PNG capture (`P2-4`) and tab thumbnails (`P2-1`).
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
                    let i = row + sx * 4;
                    b += u64::from(src[i]);
                    g += u64::from(src[i + 1]);
                    r += u64::from(src[i + 2]);
                    a += u64::from(src[i + 3]);
                    n += 1;
                }
            }
            let dst = ((y as usize) * (tw as usize) + (x as usize)) * 4;
            out[dst] = (b / n) as u8;
            out[dst + 1] = (g / n) as u8;
            out[dst + 2] = (r / n) as u8;
            out[dst + 3] = (a / n) as u8;
        }
    }
    out
}
