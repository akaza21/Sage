use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use gpui::{DevicePixels, ParsedSvg, RenderImage, SvgRenderer, SvgSize, size};
use sage_core::sync::lock;

use super::sanitize::{contains_unsafe_uri_or_path, has_inline_event_handler};

pub(super) type Rect = (f32, f32, f32, f32);

const DEFAULT_SVG_SIZE: (f32, f32) = (640.0, 360.0);
pub(super) const MAX_SVG_DIMENSION: f32 = 16384.0;
const MAX_SVG_DEPTH: usize = 48;

static RASTER_LOCK: Mutex<()> = Mutex::new(());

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

const LAYER_PROPERTIES: [&str; 6] = [
    "mask",
    "filter",
    "clip-path",
    "mix-blend-mode",
    "isolation",
    "opacity",
];

fn has_layer_property(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    let in_word = |c: char| c.is_ascii_alphanumeric() || c == '-';
    LAYER_PROPERTIES.iter().any(|property| {
        lower.match_indices(property).any(|(at, _)| {
            !lower[..at].ends_with(in_word) && !lower[at + property.len()..].starts_with(in_word)
        })
    })
}

pub(super) fn svg_tag_starts(lower: &str) -> impl Iterator<Item = usize> {
    lower.match_indices("<svg").filter_map(|(at, tag)| {
        let next = lower.as_bytes().get(at + tag.len());
        next.is_none_or(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>'))
            .then_some(at)
    })
}

pub(super) fn skip_xml_special(rest: &str) -> Option<Result<usize, &'static str>> {
    [
        ("<!--", "-->", "comment"),
        ("<![CDATA[", "]]>", "CDATA section"),
        ("<?", "?>", "processing instruction"),
    ]
    .into_iter()
    .find_map(|(open, close, name)| {
        let end = rest.strip_prefix(open)?.find(close);
        Some(end.map(|at| open.len() + at + close.len()).ok_or(name))
    })
}

pub(super) struct Tag<'a> {
    pub name: &'a str,
    pub attrs: &'a str,
    pub len: usize,
}

impl<'a> Tag<'a> {
    pub(super) fn read(rest: &'a str) -> Option<Self> {
        let opened = rest.strip_prefix('<')?;
        let close = find_tag_close(rest)?;
        let inner = &opened[..close - 1];
        let ends_name = |c: char| c.is_ascii_whitespace() || matches!(c, '/' | '<');
        let (name, attrs) = inner.split_at(inner.find(ends_name).unwrap_or(inner.len()));
        Some(Self {
            name,
            attrs,
            len: close + 1,
        })
    }

    pub(super) fn closes_itself(&self) -> bool {
        self.attrs.trim_end().ends_with('/')
    }
}

fn blocked<T>(what: &str) -> Result<T, String> {
    Err(format!("SVG preview blocked {what}."))
}

fn scan_unsafe_svg_tags(text: &str, is_raw_svg: bool) -> Result<(), String> {
    let mut pos = 0;
    let mut saw_root = false;
    let mut open_layers: Vec<bool> = Vec::with_capacity(MAX_SVG_DEPTH);
    let encoded = |value: &str| value.contains(['&', '\\']);
    while let Some(rel) = text[pos..].find('<') {
        pos += rel;
        let rest = &text[pos..];
        if let Some(skipped) = skip_xml_special(rest) {
            pos += skipped.or_else(|name| blocked(&format!("unclosed {name}")))?;
            continue;
        }
        if rest.starts_with("</") {
            let Some(end) = rest.find('>') else {
                break;
            };
            open_layers.pop();
            pos += end + 1;
            continue;
        }
        if rest.starts_with("<!") {
            return blocked("unsafe XML declaration");
        }
        let Some(tag) = Tag::read(rest) else {
            return blocked("unclosed element tag");
        };
        let name = tag.name;
        let local = name.rsplit_once(':').map_or(name, |(_, local)| local);
        let local = local.to_ascii_lowercase();
        if BLOCKED_SVG_TAGS.contains(&local.as_str())
            || (is_raw_svg && matches!(local.as_str(), "marker" | "style"))
        {
            return blocked(&format!("unsafe construct `<{name}>`"));
        }
        if local == "svg" {
            if saw_root || !open_layers.is_empty() {
                return blocked("nested `<svg>` element");
            }
            saw_root = true;
        }
        if has_inline_event_handler(tag.attrs) {
            return blocked("inline `on*` event handler");
        }
        if contains_unsafe_uri_or_path(tag.attrs) {
            return blocked("unsafe URI or local/UNC path");
        }
        if is_raw_svg && encoded(tag.attrs) {
            return blocked("entity or escape inside element attributes");
        }
        if !is_raw_svg && extract_attr(tag.attrs, "style").is_some_and(encoded) {
            return blocked("encoded `style` attribute");
        }
        let is_layer = has_layer_property(tag.attrs);
        if is_layer && open_layers.contains(&true) {
            return Err("SVG preview exceeds maximum nested layer depth (1).".into());
        }
        pos += tag.len;
        if tag.closes_itself() {
            continue;
        }
        if local == "style" {
            let close = format!("</{}", name.to_ascii_lowercase());
            let Some(end) = text[pos..].to_ascii_lowercase().find(&close) else {
                return blocked("unclosed `<style>` block");
            };
            let body = &text[pos..pos + end];
            if encoded(body) || body.contains('<') {
                return blocked("nested or encoded content inside `<style>`");
            }
            if has_layer_property(body) {
                return blocked("layer rules inside `<style>`");
            }
            pos += end;
            let Some(end) = text[pos..].find('>') else {
                return blocked("malformed `</style>` tag");
            };
            pos += end + 1;
            continue;
        }
        if open_layers.len() >= MAX_SVG_DEPTH {
            return Err(format!(
                "SVG preview exceeds maximum nesting depth ({MAX_SVG_DEPTH})."
            ));
        }
        open_layers.push(is_layer);
    }
    Ok(())
}

fn find_tag_close(rest: &str) -> Option<usize> {
    let mut quote = None;
    rest.bytes().enumerate().skip(1).find_map(|(at, byte)| {
        match quote {
            Some(open) if open == byte => quote = None,
            None if matches!(byte, b'"' | b'\'') => quote = Some(byte),
            None if byte == b'>' => return Some(at),
            _ => {}
        }
        None
    })
}

pub(super) fn validate_diagram_svg(bytes: &[u8], is_raw_svg: bool) -> Result<(), String> {
    crate::runtime::validate_safe_svg_bytes(bytes).map_err(|err| err.to_string())?;
    let text =
        std::str::from_utf8(bytes).map_err(|_| "SVG payload is not valid UTF-8.".to_owned())?;
    if contains_unsafe_uri_or_path(text) {
        return blocked("unsafe URI or local/UNC path");
    }
    scan_unsafe_svg_tags(text, is_raw_svg)
}

pub(super) fn find_svg_open_tag(svg: &str) -> Option<(usize, usize)> {
    let start = svg_tag_starts(&svg.to_ascii_lowercase()).next()?;
    Some((start, svg[start..].find('>')? + start))
}

fn find_attr(tag: &str, attr: &str) -> Option<(usize, std::ops::Range<usize>)> {
    let lower = tag.to_ascii_lowercase();
    lower.match_indices(attr).find_map(|(start, _)| {
        if !lower[..start].ends_with(|c: char| c.is_ascii_whitespace()) {
            return None;
        }
        let value = tag[start + attr.len()..].trim_start().strip_prefix('=')?;
        let value = value.trim_start();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let from = tag.len() - value.len() + 1;
        Some((start, from..from + value[1..].find(quote)?))
    })
}

pub(super) fn extract_attr<'a>(tag: &'a str, attr: &str) -> Option<&'a str> {
    find_attr(tag, attr).map(|(_, value)| &tag[value])
}

pub(super) fn without_attrs(tag: &str, attrs: &[&str]) -> String {
    let mut tag = tag.to_owned();
    for attr in attrs {
        if let Some((start, value)) = find_attr(&tag, attr) {
            tag.replace_range(start - 1..value.end + 1, "");
        }
    }
    tag
}

pub(super) fn parse_svg_dimensions(svg: &str) -> (f32, f32) {
    let Some((start, end)) = find_svg_open_tag(svg) else {
        return DEFAULT_SVG_SIZE;
    };
    let tag = &svg[start..=end];
    let side = |name| {
        let raw = extract_attr(tag, name)?.trim();
        let number = raw.strip_suffix("px").or_else(|| raw.strip_suffix("PX"));
        let number = number.unwrap_or(raw).trim().parse::<f32>().ok()?;
        (number.is_finite() && number > 0.0).then_some(number)
    };
    let (w, h) = match (side("width"), side("height"), parse_viewbox_rect(tag)) {
        (Some(w), Some(h), _) => (w, h),
        (Some(w), None, Some((_, _, vw, vh))) => (w, w * (vh / vw)),
        (None, Some(h), Some((_, _, vw, vh))) => (h * (vw / vh), h),
        (None, None, Some((_, _, vw, vh))) => (vw, vh),
        _ => DEFAULT_SVG_SIZE,
    };
    let shrink = (MAX_SVG_DIMENSION / w.max(h)).min(1.0);
    ((w * shrink).max(1.0), (h * shrink).max(1.0))
}

pub(super) fn parse_viewbox_rect(tag: &str) -> Option<Rect> {
    let mut numbers = extract_attr(tag, "viewbox")?
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|part| !part.is_empty())
        .map(|part| part.parse::<f32>().ok().filter(|n| n.is_finite()));
    let mut next = || numbers.next().flatten();
    let (x, y, w, h) = (next()?, next()?, next()?, next()?);
    (w > 0.0 && h > 0.0).then_some((x, y, w, h))
}

pub(super) fn render_image_byte_size(img: &RenderImage) -> usize {
    let side = |pixels: DevicePixels| pixels.0.max(0) as usize;
    let size = img.size(0);
    side(size.width)
        .saturating_mul(side(size.height))
        .saturating_mul(4)
}

fn with_raster_lock<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let _serial = lock(&RASTER_LOCK);
    catch_unwind(AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err("SVG renderer failed on malformed input.".into()))
}

pub(super) fn parse_svg_locked(svg: &[u8], renderer: &SvgRenderer) -> Result<ParsedSvg, String> {
    with_raster_lock(|| {
        renderer
            .parse_svg(svg)
            .map_err(|e| format!("Failed to parse SVG: {e}"))
    })
}

pub(super) fn render_parsed_locked(
    parsed: &ParsedSvg,
    (px_w, px_h): (i32, i32),
    renderer: &SvgRenderer,
) -> Result<Arc<RenderImage>, String> {
    let target = SvgSize::ExactSize(size(DevicePixels(px_w.max(1)), DevicePixels(px_h.max(1))));
    with_raster_lock(|| {
        renderer
            .render_parsed(parsed, target)
            .map_err(|e| format!("Failed to rasterize SVG: {e}"))
    })
}

pub(super) fn ensure_svg_xmlns(svg: &str) -> String {
    let mut svg = svg.to_owned();
    if let Some((start, end)) = find_svg_open_tag(&svg)
        && extract_attr(&svg[start..=end], "xmlns").is_none()
    {
        svg.insert_str(start + 4, " xmlns=\"http://www.w3.org/2000/svg\"");
    }
    svg
}
