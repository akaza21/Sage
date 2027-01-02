use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use gpui::{ParsedSvg, SvgRenderer};
use sage_core::sync::lock;

use super::finished::{DiagramId, render_diagram};
use super::hit_index::DiagramHitIndex;
use super::normalize::{ViewportRasterPlan, ViewportRasterSpec, compute_viewport_raster_plan};
use super::svg_safe::{
    Rect, find_svg_open_tag, parse_svg_dimensions, parse_svg_locked, parse_viewbox_rect,
    without_attrs,
};
use super::svg_theme::{diagram_theme_hex, with_mermaid_text_weight};
use super::text_extract::{DiagramTextOverlay, split_shapes_and_text_runs};
use super::text_overlay::should_use_native_text_overlay;
use super::{MermaidError, RenderedDiagram};

const PARSED_SVG_LRU_CAP: usize = 4;
const MAX_PARSED_SVG_CACHE_BYTES: usize = 2 * 1024 * 1024;
const PARSED_TREE_EXPANSION: usize = 4;
const PARSED_TREE_BASE_OVERHEAD: usize = 4096;

pub(super) fn text_and_hit_bytes(
    text: Option<&DiagramTextOverlay>,
    hits: Option<&DiagramHitIndex>,
) -> usize {
    text.map_or(0, DiagramTextOverlay::estimated_bytes)
        + hits.map_or(0, DiagramHitIndex::estimated_bytes)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Drawn {
    Shapes,
    Whole { bold: bool },
}

#[derive(Clone)]
struct ParsedSvgEntry {
    key: (DiagramId, Drawn),
    diagram: Arc<RenderedDiagram>,
    changed_svg: Option<Arc<Vec<u8>>>,
    text_overlay: Option<Arc<DiagramTextOverlay>>,
    split_failed: bool,
    parsed: Option<Arc<ParsedSvg>>,
    last_crop: Option<([i32; 4], Arc<ParsedSvg>)>,
    base_bytes: usize,
}

impl ParsedSvgEntry {
    fn new(
        key: (DiagramId, Drawn),
        diagram: Arc<RenderedDiagram>,
        changed_svg: Option<Vec<u8>>,
        text_overlay: Option<DiagramTextOverlay>,
        split_failed: bool,
    ) -> Self {
        let base_bytes = diagram.byte_size()
            + changed_svg.as_ref().map_or(0, Vec::len)
            + text_and_hit_bytes(text_overlay.as_ref(), None);
        Self {
            key,
            diagram,
            changed_svg: changed_svg.map(Arc::new),
            text_overlay: text_overlay.map(Arc::new),
            split_failed,
            parsed: None,
            last_crop: None,
            base_bytes,
        }
    }

    fn svg(&self) -> &[u8] {
        self.changed_svg.as_deref().unwrap_or(&self.diagram.svg)
    }

    fn parsed_tree_bytes(&self) -> usize {
        let per_tree = self
            .svg()
            .len()
            .saturating_mul(PARSED_TREE_EXPANSION)
            .saturating_add(PARSED_TREE_BASE_OVERHEAD);
        let trees = usize::from(self.parsed.is_some()) + usize::from(self.last_crop.is_some());
        per_tree.saturating_mul(trees)
    }

    fn total_bytes(&self) -> usize {
        self.base_bytes.saturating_add(self.parsed_tree_bytes())
    }

    fn tree(
        &mut self,
        crop: Option<Rect>,
        renderer: &SvgRenderer,
    ) -> Result<(Arc<ParsedSvg>, bool), MermaidError> {
        let Some(crop) = crop else {
            if let Some(tree) = &self.parsed {
                return Ok((Arc::clone(tree), true));
            }
            let tree =
                Arc::new(parse_svg_locked(self.svg(), renderer).map_err(MermaidError::Raster)?);
            self.parsed = Some(Arc::clone(&tree));
            return Ok((tree, false));
        };
        let (x, y, w, h) = crop;
        let place = [x, y, w, h].map(|side| (side * 100.0).round() as i32);
        if let Some((cached, tree)) = &self.last_crop
            && *cached == place
        {
            return Ok((Arc::clone(tree), true));
        }
        let cropped = crop_svg_viewbox(self.svg(), crop);
        let svg = cropped.as_deref().unwrap_or(self.svg());
        let tree = Arc::new(parse_svg_locked(svg, renderer).map_err(MermaidError::Raster)?);
        self.last_crop = Some((place, Arc::clone(&tree)));
        Ok((tree, false))
    }
}

struct ParsedSvgLru {
    entries: VecDeque<ParsedSvgEntry>,
    hits: u64,
    misses: u64,
}

static PARSED_SVGS: Mutex<ParsedSvgLru> = Mutex::new(ParsedSvgLru {
    entries: VecDeque::new(),
    hits: 0,
    misses: 0,
});

impl ParsedSvgLru {
    fn total_bytes(&self) -> usize {
        self.entries.iter().map(ParsedSvgEntry::total_bytes).sum()
    }

    fn tree_bytes(&self) -> usize {
        self.entries
            .iter()
            .map(ParsedSvgEntry::parsed_tree_bytes)
            .sum()
    }

    fn find(&self, matches: impl Fn(&(DiagramId, Drawn)) -> bool) -> Option<ParsedSvgEntry> {
        self.entries.iter().rev().find(|e| matches(&e.key)).cloned()
    }

    fn insert(&mut self, entry: ParsedSvgEntry) {
        self.entries.retain(|old| old.key != entry.key);
        let incoming = entry.total_bytes();
        if incoming > MAX_PARSED_SVG_CACHE_BYTES {
            return;
        }
        while self.entries.len() >= PARSED_SVG_LRU_CAP
            || self.total_bytes().saturating_add(incoming) > MAX_PARSED_SVG_CACHE_BYTES
        {
            if self.entries.pop_front().is_none() {
                break;
            }
        }
        self.entries.push_back(entry);
    }
}

pub fn parsed_svg_cache_stats() -> (usize, usize, u64, u64) {
    let cache = lock(&PARSED_SVGS);
    let count = cache.entries.len();
    (count, cache.total_bytes(), cache.hits, cache.misses)
}

pub fn parsed_svg_tree_bytes() -> usize {
    lock(&PARSED_SVGS).tree_bytes()
}

pub fn clear_parsed_svg_cache() {
    let mut cache = lock(&PARSED_SVGS);
    cache.entries.clear();
    (cache.hits, cache.misses) = (0, 0);
}

fn crop_svg_viewbox(svg: &[u8], (x, y, w, h): Rect) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(svg).ok()?;
    let (start, end) = find_svg_open_tag(text)?;
    let tag = &text[start..end];
    let (full_w, full_h) = parse_svg_dimensions(&text[start..=end]);
    let (left, top, box_w, box_h) = parse_viewbox_rect(tag).unwrap_or((0.0, 0.0, full_w, full_h));
    let (scale_x, scale_y) = (box_w / full_w, box_h / full_h);
    let cropped = format!(
        "{}{} width=\"{w:.2}\" height=\"{h:.2}\" viewBox=\"{:.2} {:.2} {:.2} {:.2}\"{}",
        &text[..start],
        without_attrs(tag, &["viewbox", "width", "height"]),
        left + x * scale_x,
        top + y * scale_y,
        (w * scale_x).max(1.0),
        (h * scale_y).max(1.0),
        &text[end..],
    );
    Some(cropped.into_bytes())
}

type ResolvedTree = (
    Arc<ParsedSvg>,
    ViewportRasterPlan,
    Arc<RenderedDiagram>,
    Option<Arc<DiagramTextOverlay>>,
);

pub(super) fn resolve_parsed_tree(
    src: &str,
    raw: bool,
    dark: bool,
    spec: ViewportRasterSpec,
    renderer: &SvgRenderer,
) -> Result<ResolvedTree, MermaidError> {
    let id = DiagramId::of(src, raw, dark);
    let known = lock(&PARSED_SVGS).find(|(known, _)| *known == id);
    let (diagram, split_failed) = match known {
        Some(entry) => (entry.diagram, entry.split_failed),
        None => (render_diagram(src, raw, dark)?, false),
    };
    let plan = compute_viewport_raster_plan(diagram.width, diagram.height, spec);
    let cached = |key| lock(&PARSED_SVGS).find(|known| *known == key);
    let shapes = || {
        let key = (id, Drawn::Shapes);
        cached(key).or_else(|| {
            let color = diagram_theme_hex(dark).text;
            let (svg, text) =
                split_shapes_and_text_runs(&diagram.svg, &diagram.text_boxes, &color)?;
            let diagram = Arc::clone(&diagram);
            Some(ParsedSvgEntry::new(
                key,
                diagram,
                Some(svg),
                Some(text),
                false,
            ))
        })
    };
    let wants_shapes = should_use_native_text_overlay(raw, plan.shown_scale, 1) && !split_failed;
    let mut entry = wants_shapes.then(shapes).flatten().unwrap_or_else(|| {
        let bold = !raw && plan.bold_small_text;
        let key = (id, Drawn::Whole { bold });
        cached(key).unwrap_or_else(|| {
            let svg = (!raw)
                .then(|| with_mermaid_text_weight(&diagram.svg, bold))
                .flatten();
            let split_failed = split_failed || wants_shapes;
            ParsedSvgEntry::new(key, Arc::clone(&diagram), svg, None, split_failed)
        })
    });
    let (tree, was_parsed) = entry.tree(plan.crop, renderer)?;
    let text_overlay = entry.text_overlay.clone();
    let mut cache = lock(&PARSED_SVGS);
    if was_parsed {
        cache.hits += 1;
    } else {
        cache.misses += 1;
    }
    cache.insert(entry);
    Ok((tree, plan, diagram, text_overlay))
}
