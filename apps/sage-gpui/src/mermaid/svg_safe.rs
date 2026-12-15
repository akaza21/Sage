//! Safe SVG tag inspection, `<use>`/external-resource gating, dimension parsing, and rasterization.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{DevicePixels, RenderImage, SvgRenderer, SvgSize, size};

use super::normalize::{
    LightboxRasterSpec, compute_inline_raster_size, compute_lightbox_raster_plan,
};
use super::sanitize::{contains_unsafe_uri_or_path, has_inline_event_handler};

const DEFAULT_SVG_SIZE: (f32, f32) = (640.0, 360.0);
pub(super) const MAX_SVG_DIMENSION: f32 = 4096.0;
pub(super) const MAX_DISPLAY_H: f32 = 640.0;
const MAX_SVG_DEPTH: usize = 48;
const MAX_LAYER_DEPTH: usize = 1;

static RASTER_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

const BLOCKED_SVG_TAGS: &[&str] = &[
    "use",
    "script",
    "image",
    "feimage",
    "foreignobject",
    "mask",
    "filter",
    "pattern",
    "clippath",
    "iframe",
    "object",
    "embed",
    "applet",
    "handler",
    "listener",
    "set",
    "animate",
    "animatetransform",
    "animatemotion",
];

fn has_layer_property(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    for prop in ["mask", "filter", "clip-path", "mix-blend-mode", "isolation"] {
        let mut pos = 0;
        while let Some(rel) = lower[pos..].find(prop) {
            let start = pos + rel;
            let end = start + prop.len();
            let before_ok = start == 0
                || !lower.as_bytes()[start - 1].is_ascii_alphanumeric()
                    && lower.as_bytes()[start - 1] != b'-';
            let after_ok = lower
                .as_bytes()
                .get(end)
                .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'-');
            if before_ok && after_ok {
                return true;
            }
            pos = end;
        }
    }
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("opacity") {
        let start = pos + rel;
        let end = start + 7;
        let before_ok = start == 0
            || !lower.as_bytes()[start - 1].is_ascii_alphanumeric()
                && lower.as_bytes()[start - 1] != b'-';
        let after_ok = lower
            .as_bytes()
            .get(end)
            .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'-');
        if before_ok && after_ok {
            return true;
        }
        pos = end;
    }
    false
}

fn find_tag_start(lower: &str, prefix: &str) -> Option<usize> {
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find(prefix) {
        let start = pos + rel;
        let after = start + prefix.len();
        if lower
            .as_bytes()
            .get(after)
            .is_none_or(|b| b.is_ascii_whitespace() || *b == b'/' || *b == b'>')
        {
            return Some(start);
        }
        pos = after;
    }
    None
}

fn scan_unsafe_svg_tags(text: &str, is_raw_svg: bool) -> Result<(), String> {
    let mut pos = 0usize;
    let mut saw_root_svg = false;
    let mut layer_stack: Vec<bool> = Vec::with_capacity(MAX_SVG_DEPTH);
    let mut layer_depth = 0usize;
    while let Some(rel) = text[pos..].find('<') {
        let start = pos + rel;
        let rest = &text[start..];
        if let Some(after) = rest.strip_prefix("<!--") {
            let Some(end) = after.find("-->") else {
                return Err("SVG preview blocked unclosed comment.".into());
            };
            pos = start + 4 + end + 3;
            continue;
        }
        if let Some(after) = rest.strip_prefix("<![CDATA[") {
            let Some(end) = after.find("]]>") else {
                return Err("SVG preview blocked unclosed CDATA section.".into());
            };
            pos = start + 9 + end + 3;
            continue;
        }
        if let Some(after) = rest.strip_prefix("<?") {
            let Some(end) = after.find("?>") else {
                return Err("SVG preview blocked unclosed processing instruction.".into());
            };
            pos = start + 2 + end + 2;
            continue;
        }
        if rest.starts_with("</") {
            let Some(end) = rest.find('>') else {
                break;
            };
            if let Some(was_layer) = layer_stack.pop()
                && was_layer
            {
                layer_depth = layer_depth.saturating_sub(1);
            }
            pos = start + end + 1;
            continue;
        }
        if rest.starts_with("<!") {
            return Err("SVG preview blocked unsafe XML declaration.".into());
        }
        let Some(tag_close) = find_tag_close(rest) else {
            return Err("SVG preview blocked unclosed element tag.".into());
        };
        let after_lt = &rest[1..tag_close];
        let name_end = after_lt
            .bytes()
            .position(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>' | b'<'))
            .unwrap_or(after_lt.len());
        let name = &after_lt[..name_end];
        let local = name
            .rsplit_once(':')
            .map_or(name, |(_, local)| local)
            .to_ascii_lowercase();
        if BLOCKED_SVG_TAGS.contains(&local.as_str())
            || (is_raw_svg && matches!(local.as_str(), "marker" | "style"))
        {
            return Err(format!("SVG preview blocked unsafe construct `<{name}>`."));
        }
        if local == "svg" {
            if saw_root_svg || !layer_stack.is_empty() {
                return Err("SVG preview blocked nested `<svg>` element.".into());
            }
            saw_root_svg = true;
        }
        let attrs = &after_lt[name_end..];
        if has_inline_event_handler(attrs) {
            return Err("SVG preview blocked inline `on*` event handler.".into());
        }
        if contains_unsafe_uri_or_path(attrs) {
            return Err("SVG preview blocked unsafe URI or local/UNC path.".into());
        }
        if is_raw_svg && (attrs.contains('&') || attrs.contains('\\')) {
            return Err("SVG preview blocked entity or escape inside element attributes.".into());
        }
        if !is_raw_svg
            && let Some(style_val) = extract_attr(after_lt, "style")
            && (style_val.contains('&') || style_val.contains('\\'))
        {
            return Err("SVG preview blocked encoded `style` attribute.".into());
        }
        let self_closing = attrs.trim_end().ends_with('/');
        let is_layer = has_layer_property(attrs);
        if is_layer && layer_depth + 1 > MAX_LAYER_DEPTH {
            return Err(format!(
                "SVG preview exceeds maximum nested layer depth ({MAX_LAYER_DEPTH})."
            ));
        }
        if local == "style" && !self_closing {
            let body_start = start + tag_close + 1;
            let close_pat = format!("</{}", name.to_ascii_lowercase());
            let lower_rem = text[body_start..].to_ascii_lowercase();
            let Some(rel_end) = lower_rem.find(&close_pat) else {
                return Err("SVG preview blocked unclosed `<style>` block.".into());
            };
            let style_body = &text[body_start..body_start + rel_end];
            if style_body.contains('&') || style_body.contains('\\') || style_body.contains('<') {
                return Err(
                    "SVG preview blocked nested or encoded content inside `<style>`.".into(),
                );
            }
            if has_layer_property(style_body) {
                return Err("SVG preview blocked layer rules inside `<style>`.".into());
            }
            let close_gt = text[body_start + rel_end..]
                .find('>')
                .map(|i| body_start + rel_end + i + 1)
                .ok_or_else(|| "SVG preview blocked malformed `</style>` tag.".to_owned())?;
            pos = close_gt;
            continue;
        }
        if !self_closing {
            if layer_stack.len() >= MAX_SVG_DEPTH {
                return Err(format!(
                    "SVG preview exceeds maximum nesting depth ({MAX_SVG_DEPTH})."
                ));
            }
            if is_layer {
                layer_depth += 1;
            }
            layer_stack.push(is_layer);
        }
        pos = start + tag_close + 1;
    }
    Ok(())
}

fn find_tag_close(rest: &str) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (idx, b) in rest.bytes().enumerate().skip(1) {
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            return Some(idx);
        }
    }
    None
}

pub(super) fn validate_diagram_svg(bytes: &[u8], is_raw_svg: bool) -> Result<(), String> {
    crate::runtime::validate_safe_svg_bytes(bytes).map_err(|err| err.to_string())?;
    let text =
        std::str::from_utf8(bytes).map_err(|_| "SVG payload is not valid UTF-8.".to_owned())?;
    if contains_unsafe_uri_or_path(text) {
        return Err("SVG preview blocked unsafe URI or local/UNC path.".into());
    }
    scan_unsafe_svg_tags(text, is_raw_svg)
}

pub(super) fn find_svg_open_tag(svg: &str) -> Option<(usize, usize)> {
    let start = find_tag_start(&svg.to_ascii_lowercase(), "<svg")?;
    Some((start, svg[start..].find('>')? + start))
}

fn extract_attr<'a>(tag: &'a str, attr: &str) -> Option<&'a str> {
    let lower = tag.to_ascii_lowercase();
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find(attr) {
        let (start, end) = (pos + rel, pos + rel + attr.len());
        if start > 0
            && lower.as_bytes()[start - 1].is_ascii_whitespace()
            && let Some(val) = tag[end..]
                .trim_start()
                .strip_prefix('=')
                .map(str::trim_start)
            && let Some(q) = val.bytes().next().filter(|&b| b == b'"' || b == b'\'')
            && let Some(q_end) = val[1..].find(q as char)
        {
            return Some(&val[1..1 + q_end]);
        }
        pos = end;
    }
    None
}

pub(super) fn parse_svg_dimensions(svg: &str) -> (f32, f32) {
    let Some((start, end)) = find_svg_open_tag(svg) else {
        return DEFAULT_SVG_SIZE;
    };
    let tag = &svg[start..=end];
    let px_dim = |raw: &str| {
        let s = raw.trim();
        let n = s
            .strip_suffix("px")
            .or_else(|| s.strip_suffix("PX"))
            .unwrap_or(s)
            .trim();
        n.parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0)
    };
    let (w, h) = (
        extract_attr(tag, "width").and_then(px_dim),
        extract_attr(tag, "height").and_then(px_dim),
    );
    let vb = extract_attr(tag, "viewbox").and_then(|raw| {
        let mut n = raw
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .filter(|p| !p.is_empty());
        let (_, _, vw, vh) = (
            n.next()?.parse::<f32>().ok()?,
            n.next()?.parse::<f32>().ok()?,
            n.next()?.parse::<f32>().ok()?,
            n.next()?.parse::<f32>().ok()?,
        );
        (vw.is_finite() && vh.is_finite() && vw > 0.0 && vh > 0.0).then_some((vw, vh))
    });
    let (rw, rh) = match (w, h, vb) {
        (Some(w), Some(h), _) => (w, h),
        (Some(w), None, Some((vw, vh))) => (w, w * (vh / vw)),
        (None, Some(h), Some((vw, vh))) => (h * (vw / vh), h),
        (None, None, Some((vw, vh))) => (vw, vh),
        _ => DEFAULT_SVG_SIZE,
    };
    let max_side = rw.max(rh);
    if max_side > MAX_SVG_DIMENSION {
        let s = MAX_SVG_DIMENSION / max_side;
        ((rw * s).max(1.0), (rh * s).max(1.0))
    } else {
        (rw.max(1.0), rh.max(1.0))
    }
}

pub(super) fn rasterize_svg_for_display(
    svg: &[u8],
    width: f32,
    height: f32,
    scale_factor: f32,
    svg_renderer: &SvgRenderer,
) -> Result<(Arc<RenderImage>, usize), String> {
    let (px_w, px_h) = compute_inline_raster_size(width, height, scale_factor);
    rasterize_svg_at_size(svg, px_w, px_h, svg_renderer)
}

pub(super) fn parse_viewbox_rect(tag: &str) -> Option<(f32, f32, f32, f32)> {
    let raw = extract_attr(tag, "viewbox")?;
    let mut nums = raw
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|p| !p.is_empty());
    match (
        nums.next().and_then(|s| s.parse::<f32>().ok()),
        nums.next().and_then(|s| s.parse::<f32>().ok()),
        nums.next().and_then(|s| s.parse::<f32>().ok()),
        nums.next().and_then(|s| s.parse::<f32>().ok()),
    ) {
        (Some(x), Some(y), Some(w), Some(h))
            if x.is_finite()
                && y.is_finite()
                && w.is_finite()
                && h.is_finite()
                && w > 0.0
                && h > 0.0 =>
        {
            Some((x, y, w, h))
        }
        _ => None,
    }
}

pub(super) type LightboxRasterOutput = (Arc<RenderImage>, usize, Option<(f32, f32, f32, f32)>);

pub(super) fn rasterize_svg_for_lightbox(
    svg: &[u8],
    width: f32,
    height: f32,
    spec: LightboxRasterSpec,
    svg_renderer: &SvgRenderer,
) -> Result<LightboxRasterOutput, String> {
    let plan = compute_lightbox_raster_plan(width, height, spec);
    if let Some(crop) = plan.crop
        && let Some(cropped_svg) = super::raster::crop_svg_viewbox(svg, crop)
    {
        let (img, bytes) = rasterize_svg_at_size(&cropped_svg, plan.px_w, plan.px_h, svg_renderer)?;
        return Ok((img, bytes, Some(crop)));
    }
    let (img, bytes) = rasterize_svg_at_size(svg, plan.px_w, plan.px_h, svg_renderer)?;
    Ok((img, bytes, None))
}

fn rasterize_svg_at_size(
    svg: &[u8],
    px_w: i32,
    px_h: i32,
    svg_renderer: &SvgRenderer,
) -> Result<(Arc<RenderImage>, usize), String> {
    let target = SvgSize::ExactSize(size(DevicePixels(px_w), DevicePixels(px_h)));
    let _serial = RASTER_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let render_image = catch_unwind(AssertUnwindSafe(|| {
        let parsed = svg_renderer
            .parse_svg(svg)
            .map_err(|e| format!("Failed to parse SVG: {e}"))?;
        svg_renderer
            .render_parsed(&parsed, target)
            .map_err(|e| format!("Failed to rasterize SVG: {e}"))
    }))
    .unwrap_or_else(|_| Err("SVG renderer failed on malformed input.".into()))?;
    let sz = render_image.size(0);
    let byte_size = (sz.width.0.max(0) as usize)
        .saturating_mul(sz.height.0.max(0) as usize)
        .saturating_mul(4);
    Ok((render_image, byte_size))
}

pub(super) fn ensure_svg_xmlns(svg: &str) -> String {
    match find_svg_open_tag(svg) {
        Some((s, e)) if extract_attr(&svg[s..=e], "xmlns").is_none() => {
            format!(
                "{} xmlns=\"http://www.w3.org/2000/svg\"{}",
                &svg[..s + 4],
                &svg[s + 4..]
            )
        }
        _ => svg.to_owned(),
    }
}
