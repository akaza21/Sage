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
    rasterize_svg_at_size, render_image_byte_size, render_parsed_locked,
};
use super::svg_theme::apply_mermaid_text_weight;
use super::{render_mermaid_svg, render_svg_diagram};

pub const PARSED_SVG_LRU_CAP: usize = 4;
pub const MAX_PARSED_SVG_CACHE_BYTES: usize = 2 * 1024 * 1024;
pub const VIEWPORT_CONTINUOUS_DEBOUNCE_MS: u64 = 90;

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

#[derive(Clone)]
struct ParsedSvgEntry {
    parsed: Arc<ParsedSvg>,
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
        self.hits = self.hits.saturating_add(1);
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

pub fn parsed_svg_cache_stats() -> (usize, usize, u64, u64) {
    let g = parsed_lru().lock().unwrap_or_else(|e| e.into_inner());
    (g.entries.len(), g.total_bytes, g.hits, g.misses)
}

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

pub(super) fn crop_svg_viewbox(svg: &[u8], crop: (f32, f32, f32, f32)) -> Option<Vec<u8>> {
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
            &text[end + 1..]
        )
        .into_bytes(),
    )
}

fn resolve_parsed_svg(
    src: &str,
    raw: bool,
    dark: bool,
    spec: ViewportRasterSpec,
    svg_renderer: &SvgRenderer,
) -> Result<(ParsedSvgEntry, ViewportRasterPlan), String> {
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
    if let Some(hit) = parsed_lru()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_exact(key)
    {
        return Ok((hit, plan));
    }
    let svg_bytes = if raw {
        base_svg
    } else {
        Arc::new(apply_mermaid_text_weight(&base_svg, key.bold_small_text))
    };
    let entry = ParsedSvgEntry {
        parsed: Arc::new(parse_svg_locked(&svg_bytes, svg_renderer)?),
        estimated_bytes: svg_bytes.len().saturating_mul(5).max(64 * 1024),
        svg: svg_bytes,
        width,
        height,
        kind,
    };
    let mut g = parsed_lru().lock().unwrap_or_else(|e| e.into_inner());
    g.misses = g.misses.saturating_add(1);
    g.insert(key, entry.clone());
    Ok((entry, plan))
}

/// Unified exact-DPI diagram rasterizer for both framed Artifact Pane and Lightbox viewports.
pub fn rasterize_diagram_for_viewport(
    src: &str,
    raw: bool,
    dark: bool,
    spec: ViewportRasterSpec,
    svg_renderer: &SvgRenderer,
) -> Result<CachedDiagram, String> {
    let (entry, plan) = resolve_parsed_svg(src, raw, dark, spec, svg_renderer)?;
    let (rw, rh) = if plan.supersample_2x {
        (plan.px_w.saturating_mul(2), plan.px_h.saturating_mul(2))
    } else {
        (plan.px_w, plan.px_h)
    };
    let (raw_img, raw_bytes, applied_crop) = if let Some(crop) = plan.crop
        && let Some(cropped_svg) = crop_svg_viewbox(&entry.svg, crop)
    {
        let (img, bytes) = rasterize_svg_at_size(&cropped_svg, rw, rh, svg_renderer)?;
        (img, bytes, Some(crop))
    } else {
        let (img, bytes) = render_parsed_locked(&entry.parsed, rw, rh, svg_renderer)?;
        (img, bytes, None)
    };
    let (render_image, byte_size) = if plan.supersample_2x {
        let down = raw_img.as_bytes(0).and_then(|bgra| {
            downsample_bgra_2x_premultiplied(bgra, plan.px_w as usize, plan.px_h as usize)
        });
        drop(raw_img);
        if let Some(bgra) = down
            && let Some(img) = bgra_to_render_image(
                plan.px_w as u32,
                plan.px_h as u32,
                &bgra,
                svg_renderer.clone(),
            )
        {
            let bytes = render_image_byte_size(&img);
            (img, bytes)
        } else {
            render_parsed_locked(&entry.parsed, plan.px_w, plan.px_h, svg_renderer)?
        }
    } else {
        (raw_img, raw_bytes)
    };
    Ok(CachedDiagram {
        render_image,
        width: entry.width,
        height: entry.height,
        byte_size,
        kind: entry.kind,
        crop: applied_crop,
    })
}

pub const fn viewport_raster_debounce_ms(has_cached: bool, discrete_click: bool) -> u64 {
    if !has_cached || discrete_click {
        0
    } else {
        VIEWPORT_CONTINUOUS_DEBOUNCE_MS
    }
}

pub fn viewport_zoom_key(spec: ViewportRasterSpec) -> u16 {
    if spec.fit_mode {
        0
    } else {
        (spec.zoom * 100.0).round().clamp(1.0, 4000.0) as u16
    }
}

pub fn viewport_crop_bucket(spec: ViewportRasterSpec, plan: ViewportRasterPlan) -> (i16, i16) {
    if let Some((cx0, cy0, _, _)) = plan.crop {
        (
            (cx0 / (spec.stage_w * 0.20).max(32.0)).round() as i16,
            (cy0 / (spec.stage_h * 0.20).max(32.0)).round() as i16,
        )
    } else {
        (0, 0)
    }
}

pub type ViewportStageKey = (u64, usize, bool, bool, u32, u16, u16, bool, u16, i16, i16);

pub fn make_viewport_stage_key(
    src: &str,
    raw: bool,
    dark: bool,
    theme_fp: u32,
    spec: ViewportRasterSpec,
    plan: ViewportRasterPlan,
) -> ViewportStageKey {
    let (cbx, cby) = viewport_crop_bucket(spec, plan);
    (
        content_hash(src),
        src.len(),
        !raw && dark,
        raw,
        theme_fp,
        plan.px_w.clamp(1, u16::MAX as i32) as u16,
        plan.px_h.clamp(1, u16::MAX as i32) as u16,
        spec.fit_mode,
        viewport_zoom_key(spec),
        cbx,
        cby,
    )
}
