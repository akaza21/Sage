//! Exact-DPI viewport rasterizer, 2× premultiplied-BGRA supersampled box downsampler,
//! and bounded `ParsedSvg` (`usvg::Tree`) LRU cache (hard `<= 4`-entry + `<= 2 MB` raw input
//! SVG byte cap, cleared on idle teardown) shared by Artifact Pane and Lightbox.

use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{ParsedSvg, RenderImage, SvgRenderer};

use super::normalize::{ViewportRasterPlan, ViewportRasterSpec, compute_viewport_raster_plan};
use super::svg_safe::{
    find_svg_open_tag, parse_svg_dimensions, parse_svg_locked, parse_viewbox_rect,
};
use super::svg_theme::{apply_mermaid_text_weight, diagram_theme_hex};
use super::text_extract::{DiagramTextOverlay, split_shapes_and_text_runs};
use super::text_overlay::should_use_native_text_overlay;
use super::{render_mermaid_svg, render_svg_diagram};

pub const PARSED_SVG_LRU_CAP: usize = 4;
/// Hard raw input SVG byte cap across the `<= 4` cached `ParsedSvg` entries (not a heap profiler
/// measurement; the cache is also cleared on idle teardown when Lightbox & Artifacts close, `F6`).
pub const MAX_PARSED_SVG_CACHE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone)]
pub struct CachedDiagram {
    pub render_image: Arc<RenderImage>,
    pub width: f32,
    pub height: f32,
    pub byte_size: usize,
    pub kind: &'static str,
    pub crop: Option<(f32, f32, f32, f32)>,
    pub text_overlay: Option<Arc<DiagramTextOverlay>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParsedSvgCacheKey {
    pub content_hash: u64,
    pub content_len: usize,
    pub dark: bool,
    pub raw: bool,
    pub theme_fp: u32,
    pub bold_small_text: bool,
    pub shapes_only: bool,
}

type CropKey = (i32, i32, i32, i32);

#[derive(Clone)]
struct ParsedSvgEntry {
    parsed: Option<Arc<ParsedSvg>>,
    last_crop: Option<(CropKey, Arc<ParsedSvg>)>,
    full_svg: Arc<Vec<u8>>,
    svg: Arc<Vec<u8>>,
    text_boxes: Arc<Vec<(f32, f32, f32, f32)>>,
    text_overlay: Option<Arc<DiagramTextOverlay>>,
    width: f32,
    height: f32,
    kind: &'static str,
    svg_bytes: usize,
}

pub(super) struct ResolvedParsedTree {
    pub tree: Arc<ParsedSvg>,
    pub width: f32,
    pub height: f32,
    pub kind: &'static str,
    pub plan: ViewportRasterPlan,
    pub text_overlay: Option<Arc<DiagramTextOverlay>>,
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
            self.total_bytes = self.total_bytes.saturating_sub(old.svg_bytes);
        }
        if entry.svg_bytes > MAX_PARSED_SVG_CACHE_BYTES {
            return;
        }
        while self.entries.len() >= PARSED_SVG_LRU_CAP
            || self.total_bytes.saturating_add(entry.svg_bytes) > MAX_PARSED_SVG_CACHE_BYTES
        {
            let Some((_, old)) = self.entries.pop_front() else {
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(old.svg_bytes);
        }
        self.total_bytes = self.total_bytes.saturating_add(entry.svg_bytes);
        self.entries.push_back((key, entry));
    }
}

/// Returns `(entries, raw_svg_bytes, hits, misses)` for the bounded `ParsedSvg` LRU cache.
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
    let want = (
        content_hash(src),
        src.len(),
        !raw && dark,
        raw,
        theme_fp,
        !raw && bold_small_text,
    );
    parsed_lru()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entries
        .iter()
        .rev()
        .find(|(k, _)| {
            (
                k.content_hash,
                k.content_len,
                k.dark,
                k.raw,
                k.theme_fp,
                k.bold_small_text,
            ) == want
        })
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

fn build_parsed_entry(
    full_svg: Arc<Vec<u8>>,
    text_boxes: Arc<Vec<(f32, f32, f32, f32)>>,
    dims: (f32, f32, &'static str),
    flags: (bool, bool, bool, bool, bool),
) -> ParsedSvgEntry {
    let (raw, dark, want_shapes, key_bold, plan_bold) = flags;
    let (svg, text_overlay) = if want_shapes {
        let hex = diagram_theme_hex(dark);
        match split_shapes_and_text_runs(&full_svg, &text_boxes, &hex.text) {
            Some((s, ov)) => (Arc::new(s), Some(Arc::new(ov))),
            None => (
                Arc::new(apply_mermaid_text_weight(&full_svg, plan_bold)),
                None,
            ),
        }
    } else if raw {
        (Arc::clone(&full_svg), None)
    } else {
        (
            Arc::new(apply_mermaid_text_weight(&full_svg, key_bold)),
            None,
        )
    };
    let svg_bytes = svg.len()
        + if Arc::ptr_eq(&svg, &full_svg) {
            0
        } else {
            full_svg.len()
        };
    ParsedSvgEntry {
        parsed: None,
        last_crop: None,
        full_svg,
        svg,
        text_boxes,
        text_overlay,
        width: dims.0,
        height: dims.1,
        kind: dims.2,
        svg_bytes,
    }
}

/// Resolves cached SVG + `ParsedSvg` without double-parsing cropped cold misses (`F7`).
pub(super) fn resolve_parsed_tree(
    src: &str,
    raw: bool,
    dark: bool,
    spec: ViewportRasterSpec,
    svg_renderer: &SvgRenderer,
) -> Result<ResolvedParsedTree, String> {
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
        shapes_only: false,
    };
    let existing = parsed_lru()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .peek_any_weight(probe);
    let (width, height, kind, full_svg, text_boxes) = if let Some(e) = existing {
        (e.width, e.height, e.kind, e.full_svg, e.text_boxes)
    } else {
        let d = if raw {
            render_svg_diagram(src)?
        } else {
            render_mermaid_svg(src, dark)?
        };
        (
            d.width,
            d.height,
            d.kind,
            Arc::new(d.svg),
            Arc::new(d.text_boxes),
        )
    };
    let plan = compute_viewport_raster_plan(width, height, spec);
    let want_shapes = should_use_native_text_overlay(raw, plan.shown_scale, 1);
    let key = ParsedSvgCacheKey {
        bold_small_text: !raw && !want_shapes && plan.bold_small_text,
        shapes_only: want_shapes,
        ..probe
    };
    let mut entry = parsed_lru()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_exact(key)
        .unwrap_or_else(|| {
            build_parsed_entry(
                full_svg,
                text_boxes,
                (width, height, kind),
                (
                    raw,
                    dark,
                    want_shapes,
                    key.bold_small_text,
                    plan.bold_small_text,
                ),
            )
        });
    let (tree, hit) = if let Some(crop) = plan.crop {
        let qk = quantize_crop(crop);
        if let Some((ck, ref cached_tree)) = entry.last_crop
            && ck == qk
        {
            (Arc::clone(cached_tree), true)
        } else {
            let cropped = crop_svg_viewbox(&entry.svg, crop);
            let parsed = Arc::new(parse_svg_locked(
                cropped.as_deref().unwrap_or(&entry.svg),
                svg_renderer,
            )?);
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
    let text_overlay = entry.text_overlay.clone();
    let mut g = parsed_lru().lock().unwrap_or_else(|e| e.into_inner());
    if hit {
        g.hits = g.hits.saturating_add(1);
    } else {
        g.misses = g.misses.saturating_add(1);
    }
    g.insert(key, entry);
    Ok(ResolvedParsedTree {
        tree,
        width,
        height,
        kind,
        plan,
        text_overlay,
    })
}
