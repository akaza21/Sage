//! Exact-DPI viewport rasterizer, 2× premultiplied-BGRA supersampled box downsampler,
//! and bounded 4-entry `ParsedSvg` (`usvg::Tree`) LRU cache shared by Artifact Pane and Lightbox.

use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{Image, ImageFormat, ParsedSvg, RenderImage, SvgRenderer};

use super::normalize::{ViewportRasterPlan, ViewportRasterSpec, compute_viewport_raster_plan};
use super::svg_safe::{
    find_svg_open_tag, parse_svg_dimensions, parse_svg_locked, parse_viewbox_rect,
};
use super::svg_theme::apply_mermaid_text_weight;
use super::{render_mermaid_svg, render_svg_diagram};

pub const PARSED_SVG_LRU_CAP: usize = 4;
pub const MAX_PARSED_SVG_CACHE_BYTES: usize = 2 * 1024 * 1024;
const BYTES_PER_SHAPED_GLYPH: usize = 1536;

#[derive(Clone)]
pub struct CachedDiagram {
    pub render_image: Arc<RenderImage>,
    pub width: f32,
    pub height: f32,
    pub byte_size: usize,
    pub kind: &'static str,
    pub crop: Option<(f32, f32, f32, f32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParsedSvgCacheKey {
    pub content_hash: u64,
    pub content_len: usize,
    pub dark: bool,
    pub raw: bool,
    pub theme_fp: u32,
    pub bold_small_text: bool,
}

type CropKey = (i32, i32, i32, i32);

#[derive(Clone)]
struct ParsedSvgEntry {
    parsed: Option<Arc<ParsedSvg>>,
    last_crop: Option<(CropKey, Arc<ParsedSvg>)>,
    svg: Arc<Vec<u8>>,
    width: f32,
    height: f32,
    kind: &'static str,
    estimated_bytes: usize,
}

#[derive(Default)]
struct ParsedSvgLru {
    entries: VecDeque<(ParsedSvgCacheKey, ParsedSvgEntry)>,
    total_bytes: usize,
    hits: u64,
    misses: u64,
}

static PARSED_SVG_LRU: OnceLock<Mutex<ParsedSvgLru>> = OnceLock::new();

fn parsed_lru() -> &'static Mutex<ParsedSvgLru> {
    PARSED_SVG_LRU.get_or_init(|| Mutex::new(ParsedSvgLru::default()))
}

impl ParsedSvgLru {
    fn get_exact(&mut self, key: ParsedSvgCacheKey) -> Option<ParsedSvgEntry> {
        let pos = self.entries.iter().position(|(k, _)| *k == key)?;
        let item = self.entries.remove(pos)?;
        let out = item.1.clone();
        self.entries.push_back(item);
        Some(out)
    }

    fn peek_any_weight(&self, b: ParsedSvgCacheKey) -> Option<ParsedSvgEntry> {
        self.entries.iter().rev().find_map(|(k, v)| {
            (k.content_hash == b.content_hash
                && k.content_len == b.content_len
                && k.dark == b.dark
                && k.raw == b.raw
                && k.theme_fp == b.theme_fp)
                .then(|| v.clone())
        })
    }

    fn insert(&mut self, key: ParsedSvgCacheKey, entry: ParsedSvgEntry) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| *k == key)
            && let Some((_, old)) = self.entries.remove(pos)
        {
            self.total_bytes = self.total_bytes.saturating_sub(old.estimated_bytes);
        }
        if entry.estimated_bytes > MAX_PARSED_SVG_CACHE_BYTES {
            return;
        }
        while self.entries.len() >= PARSED_SVG_LRU_CAP
            || self.total_bytes.saturating_add(entry.estimated_bytes) > MAX_PARSED_SVG_CACHE_BYTES
        {
            let Some((_, old)) = self.entries.pop_front() else {
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(old.estimated_bytes);
        }
        self.total_bytes = self.total_bytes.saturating_add(entry.estimated_bytes);
        self.entries.push_back((key, entry));
    }
}

/// Estimates `usvg::Tree` + SVG byte footprint from source size and shaped `<text>` glyph count
/// (`usvg` expands every glyph into vector paths) so label-heavy diagrams stay bounded (`F6`).
fn estimate_parsed_svg_bytes(svg: &[u8]) -> usize {
    let text_chars = std::str::from_utf8(svg).map_or(0usize, |s| {
        let mut count = 0usize;
        let mut rest = s;
        while let Some(pos) = rest.find("<text") {
            let after = &rest[pos + 5..];
            let Some(end) = after.find("</text>") else {
                break;
            };
            let mut in_tag = true;
            for ch in after[..end].chars() {
                if ch == '<' {
                    in_tag = true;
                } else if ch == '>' {
                    in_tag = false;
                } else if !in_tag && !ch.is_whitespace() {
                    count += 1;
                }
            }
            rest = &after[end + 7..];
        }
        count
    });
    svg.len()
        .saturating_mul(6)
        .saturating_add(text_chars.saturating_mul(BYTES_PER_SHAPED_GLYPH))
        .max(64 * 1024)
}

/// Returns `(entries, estimated_bytes, hits, misses)` for the bounded `ParsedSvg` LRU cache.
pub fn parsed_svg_cache_stats() -> (usize, usize, u64, u64) {
    let g = parsed_lru().lock().unwrap_or_else(|e| e.into_inner());
    (g.entries.len(), g.total_bytes, g.hits, g.misses)
}

/// Returns the exact SVG bytes cached and parsed by the viewport rasterizer for `(src, raw, dark, bold)`.
pub fn cached_parsed_svg_bytes(
    src: &str,
    raw: bool,
    dark: bool,
    bold_small_text: bool,
) -> Option<Vec<u8>> {
    let theme_fp = if raw {
        0
    } else {
        crate::theme::active_diagram_theme_fingerprint(dark)
    };
    let key = ParsedSvgCacheKey {
        content_hash: content_hash(src),
        content_len: src.len(),
        dark: !raw && dark,
        raw,
        theme_fp,
        bold_small_text: !raw && bold_small_text,
    };
    parsed_lru()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entries
        .iter()
        .rev()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.svg.as_ref().clone())
}

/// Clears the bounded `ParsedSvg` LRU cache and resets hit/miss counters.
pub fn clear_parsed_svg_cache() {
    *parsed_lru().lock().unwrap_or_else(|e| e.into_inner()) = ParsedSvgLru::default();
}

pub(super) fn content_hash(src: &str) -> u64 {
    let mut h = DefaultHasher::new();
    src.hash(&mut h);
    h.finish()
}

/// Premultiplied-alpha 2×2 area-average box filter downsampling straight BGRA8 `(2*dst_w, 2*dst_h)`
/// pixels to `(dst_w, dst_h)` without dark halos on transparent glyph edges.
pub fn downsample_bgra_2x_premultiplied(src: &[u8], dst_w: usize, dst_h: usize) -> Option<Vec<u8>> {
    let (src_w, src_h) = (dst_w.checked_mul(2)?, dst_h.checked_mul(2)?);
    if dst_w == 0 || dst_h == 0 || src.len() != src_w.checked_mul(src_h)?.checked_mul(4)? {
        return None;
    }
    let src_stride = src_w * 4;
    let mut out = vec![0u8; dst_w * dst_h * 4];
    for y in 0..dst_h {
        let (r0, dst_row) = ((y * 2) * src_stride, y * dst_w * 4);
        let r1 = r0 + src_stride;
        for x in 0..dst_w {
            let sx = x * 8;
            let (mut pb, mut pg, mut pr, mut sa) = (0u32, 0u32, 0u32, 0u32);
            for off in [r0 + sx, r0 + sx + 4, r1 + sx, r1 + sx + 4] {
                let a = u32::from(src[off + 3]);
                pb += u32::from(src[off]) * a;
                pg += u32::from(src[off + 1]) * a;
                pr += u32::from(src[off + 2]) * a;
                sa += a;
            }
            if sa > 0 {
                let (d, half) = (dst_row + x * 4, sa / 2);
                out[d] = ((pb + half) / sa).min(255) as u8;
                out[d + 1] = ((pg + half) / sa).min(255) as u8;
                out[d + 2] = ((pr + half) / sa).min(255) as u8;
                out[d + 3] = ((sa + 2) / 4).min(255) as u8;
            }
        }
    }
    Some(out)
}

/// Packs straight top-down BGRA8 pixels into a 70-byte `BITMAPV3HEADER` (`BI_BITFIELDS`) BMP
/// preserving full 8-bit alpha and builds a GPUI `RenderImage` with zero new crate dependencies.
pub fn bgra_to_render_image(
    width: u32,
    height: u32,
    bgra: &[u8],
    svg: SvgRenderer,
) -> Option<Arc<RenderImage>> {
    let pixel_bytes = u32::try_from(bgra.len()).ok()?;
    let file_size = 70u32.checked_add(pixel_bytes)?;
    let mut hdr = [0u8; 70];
    hdr[0..2].copy_from_slice(b"BM");
    hdr[26..30].copy_from_slice(&[1, 0, 32, 0]);
    for (off, val) in [
        (2, file_size),
        (10, 70),
        (14, 56),
        (18, width),
        (22, (-(height as i32)) as u32),
        (30, 3),
        (34, pixel_bytes),
        (54, 0x00FF_0000),
        (58, 0x0000_FF00),
        (62, 0x0000_00FF),
        (66, 0xFF00_0000),
    ] {
        hdr[off..off + 4].copy_from_slice(&val.to_le_bytes());
    }
    let mut bmp = Vec::with_capacity(file_size as usize);
    bmp.extend_from_slice(&hdr);
    bmp.extend_from_slice(bgra);
    Image::from_bytes(ImageFormat::Bmp, bmp)
        .to_image_data(svg)
        .ok()
}

fn strip_open_attr(tag: &str, name: &str) -> String {
    let lower = tag.to_ascii_lowercase();
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find(name) {
        let (start, end) = (pos + rel, pos + rel + name.len());
        if start > 0
            && lower.as_bytes()[start - 1].is_ascii_whitespace()
            && let Some(val) = tag[end..]
                .trim_start()
                .strip_prefix('=')
                .map(str::trim_start)
            && let Some(q) = val.bytes().next().filter(|&b| b == b'"' || b == b'\'')
            && let Some(q_end) = val[1..].find(q as char)
        {
            return format!(
                "{}{}",
                &tag[..start - 1],
                &tag[tag.len() - val.len() + 2 + q_end..]
            );
        }
        pos = end;
    }
    tag.to_owned()
}

fn crop_svg_viewbox(svg: &[u8], crop: (f32, f32, f32, f32)) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(svg).ok()?;
    let (start, end) = find_svg_open_tag(text)?;
    let orig_tag = &text[start..=end];
    let (orig_w, orig_h) = parse_svg_dimensions(orig_tag);
    let (ox, oy, sx, sy) = match parse_viewbox_rect(orig_tag) {
        Some((vx, vy, vw, vh)) => (vx, vy, vw / orig_w.max(1.0), vh / orig_h.max(1.0)),
        None => (0.0, 0.0, 1.0, 1.0),
    };
    let (cx, cy, cw, ch) = crop;
    let cleaned = strip_open_attr(
        &strip_open_attr(&strip_open_attr(orig_tag, "viewbox"), "width"),
        "height",
    );
    let close_idx = cleaned.len().saturating_sub(1);
    let insert = format!(
        " width=\"{cw:.2}\" height=\"{ch:.2}\" viewBox=\"{:.2} {:.2} {:.2} {:.2}\"",
        ox + cx * sx,
        oy + cy * sy,
        (cw * sx).max(1.0),
        (ch * sy).max(1.0),
    );
    Some(
        format!(
            "{}{}{}{}{}",
            &text[..start],
            &cleaned[..close_idx],
            insert,
            &cleaned[close_idx..],
            &text[end + 1..],
        )
        .into_bytes(),
    )
}

fn quantize_crop(c: (f32, f32, f32, f32)) -> CropKey {
    (
        (c.0 * 100.0).round() as i32,
        (c.1 * 100.0).round() as i32,
        (c.2 * 100.0).round() as i32,
        (c.3 * 100.0).round() as i32,
    )
}

/// Resolves cached SVG + `ParsedSvg` without double-parsing cropped cold misses (`F7`).
pub(super) fn resolve_parsed_tree(
    src: &str,
    raw: bool,
    dark: bool,
    spec: ViewportRasterSpec,
    svg_renderer: &SvgRenderer,
) -> Result<(Arc<ParsedSvg>, f32, f32, &'static str, ViewportRasterPlan), String> {
    let theme_fp = if raw {
        0
    } else {
        crate::theme::active_diagram_theme_fingerprint(dark)
    };
    let probe = ParsedSvgCacheKey {
        content_hash: content_hash(src),
        content_len: src.len(),
        dark: !raw && dark,
        raw,
        theme_fp,
        bold_small_text: false,
    };
    let existing = parsed_lru()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .peek_any_weight(probe);
    let (width, height, kind, base_svg) = if let Some(entry) = existing {
        (entry.width, entry.height, entry.kind, entry.svg)
    } else {
        let d = if raw {
            render_svg_diagram(src)?
        } else {
            render_mermaid_svg(src, dark)?
        };
        (d.width, d.height, d.kind, Arc::new(d.svg))
    };
    let plan = compute_viewport_raster_plan(width, height, spec);
    let key = ParsedSvgCacheKey {
        bold_small_text: !raw && plan.bold_small_text,
        ..probe
    };
    let mut entry = parsed_lru()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_exact(key)
        .unwrap_or_else(|| {
            let svg = if raw {
                base_svg
            } else {
                Arc::new(apply_mermaid_text_weight(&base_svg, key.bold_small_text))
            };
            ParsedSvgEntry {
                parsed: None,
                last_crop: None,
                estimated_bytes: estimate_parsed_svg_bytes(&svg),
                svg,
                width,
                height,
                kind,
            }
        });
    let (tree, hit) = if let Some(crop) = plan.crop {
        let qk = quantize_crop(crop);
        if let Some((ck, ref cached_tree)) = entry.last_crop
            && ck == qk
        {
            (Arc::clone(cached_tree), true)
        } else {
            let cropped = crop_svg_viewbox(&entry.svg, crop);
            let bytes = cropped.as_deref().unwrap_or(&entry.svg);
            let parsed = Arc::new(parse_svg_locked(bytes, svg_renderer)?);
            entry.last_crop = Some((qk, Arc::clone(&parsed)));
            (parsed, false)
        }
    } else if let Some(ref cached_tree) = entry.parsed {
        (Arc::clone(cached_tree), true)
    } else {
        let parsed = Arc::new(parse_svg_locked(&entry.svg, svg_renderer)?);
        entry.parsed = Some(Arc::clone(&parsed));
        (parsed, false)
    };
    let mut g = parsed_lru().lock().unwrap_or_else(|e| e.into_inner());
    if hit {
        g.hits = g.hits.saturating_add(1);
    } else {
        g.misses = g.misses.saturating_add(1);
    }
    g.insert(key, entry);
    Ok((tree, width, height, kind, plan))
}
