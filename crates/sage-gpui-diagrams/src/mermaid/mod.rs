pub mod canvas;
mod canvas_header;
mod canvas_menu;
mod card;
mod chosen_zoom;
pub mod export;
mod finished;
pub mod hit_index;
pub use sage_gpui_core::highlight;
mod hit_index_extract;
mod lightbox_cache;
pub mod node_annotations;
mod normalize;
mod raster;
mod sanitize;
mod stage_callout;
mod stage_overlay;
mod svg_safe;
mod svg_theme;
pub mod text_extract;
mod text_overlay;
mod text_parse;
pub mod viewers;
pub mod viewport_pool;
mod viewport_raster;
mod zoom_controls;
pub mod zoom_pan;
pub mod zoom_stage;

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use mermaid_rs_renderer::{
    DiagramKind, LayoutConfig, Theme, compute_layout, parse_mermaid_strict, render_svg,
};

pub use canvas::{
    DiagramCanvasOptions, render_diagram_canvas, render_diagram_canvas_with_options,
    render_mermaid_card, render_svg_card,
};
pub use canvas_header::menu_button;
pub use canvas_menu::DiagramMenu;
pub use card::cached_diagram;
pub use card::{
    DiagramCache, DiagramCacheKey, DiagramEntryState, MAX_CACHE_BYTES, diagram_cache_bytes,
    diagram_cache_memory_stat, known_diagram_size, make_diagram_cache_key,
};
pub use export::SavedPicture;
pub use export::prepare_export_svg;
pub use finished::DiagramId;
pub use lightbox_cache::{
    LightboxDiagramExtras, LightboxHiResCache, LightboxHiResDiagram, LightboxHiResKey,
    current_lightbox_hi_res, install_diagram_cache_hooks, lightbox_diagram_extras,
    pack_lightbox_diagram_extras, request_lightbox_hi_res, set_lightbox_hi_res,
};
pub use node_annotations::{AnnotatedDiagramNode, DiagramNodeAnnotate, DiagramNodeHooks};
pub use normalize::{
    BOLD_SMALL_TEXT_SCALE_THRESHOLD, DIAGRAM_NATURAL_FONT_PX, DiagramDisplayLayout,
    MAX_LIGHTBOX_RASTER_PIXELS, ViewportRasterPlan, ViewportRasterSpec,
    compute_diagram_display_layout, compute_viewport_raster_plan,
};
pub use raster::{
    CachedDiagram, DiagramRasterSpec, ViewportDrawing, ViewportKey, queued_raster_buffer_bytes,
    rasterize_diagram_for_export, rasterize_diagram_for_inline, rasterize_diagram_for_viewport,
    rasterize_diagram_for_viewport_cancellable,
};
use sage_gpui_core::mermaid_fence::first_header_line;
pub use sage_gpui_core::mermaid_fence::{
    MAX_DIAGRAMS_PER_MESSAGE, MarkdownSegment, detect_mermaid_kind, is_supported_mermaid_header,
    is_text_drawing, needs_segments, split_mermaid_blocks,
};
use svg_safe::{
    Rect, ensure_svg_xmlns, find_svg_open_tag, parse_svg_dimensions, validate_diagram_svg,
};
pub use svg_theme::{DiagramThemeHex, diagram_theme_hex};
pub use text_extract::{
    DiagramTextOverlay, DiagramTextRun, MAX_NATIVE_TEXT_RUNS, split_shapes_and_text_runs,
};
pub use text_overlay::{
    ViewportImageCrop, render_image_with_optional_overlay, should_use_native_text_overlay,
};
pub use viewport_pool::{
    LIGHTBOX_STAGE_ID, LightboxRasterRequest, RasterMemoryStats, ViewportRasterRequest,
    release_all_viewport_rasters, release_viewport_raster, request_lightbox_viewport_raster,
    reset_viewport_raster_counters, viewport_raster_for_stage, viewport_raster_memory_stat,
    viewport_raster_memory_stats, viewport_raster_pool_bytes,
};
pub use viewport_raster::{clear_parsed_svg_cache, parsed_svg_cache_stats, parsed_svg_tree_bytes};

const MAX_INPUT_BYTES: usize = 32 * 1024;
const MAX_BLOCK_COLUMNS: usize = 256;

#[derive(Debug, Clone, PartialEq)]
pub struct RenderedDiagram {
    pub svg: Vec<u8>,
    pub width: f32,
    pub height: f32,
    pub kind: &'static str,
    pub text_boxes: Vec<Rect>,
    pub hit_index: Option<Arc<hit_index::DiagramHitIndex>>,
}

impl RenderedDiagram {
    fn byte_size(&self) -> usize {
        let hits = self.hit_index.as_deref();
        self.svg.len()
            + self.text_boxes.len() * std::mem::size_of::<Rect>()
            + hits.map_or(0, hit_index::DiagramHitIndex::estimated_bytes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MermaidError {
    InputTooLarge,
    Empty,
    Unsupported(String),
    UnsafeSvg(String),
    InvalidSvg(String),
    Parse(String),
    Raster(String),
}

impl fmt::Display for MermaidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputTooLarge => write!(
                f,
                "Mermaid diagram exceeds the {} KiB input limit.",
                MAX_INPUT_BYTES / 1024
            ),
            Self::Empty => write!(f, "Mermaid diagram is empty."),
            Self::Unsupported(kind) => write!(f, "Unsupported Mermaid diagram type '{kind}'."),
            Self::UnsafeSvg(msg) | Self::InvalidSvg(msg) | Self::Raster(msg) => write!(f, "{msg}"),
            Self::Parse(msg) => write!(f, "Mermaid parse error: {msg}"),
        }
    }
}

impl std::error::Error for MermaidError {}

fn sage_mermaid_theme(dark: bool) -> Theme {
    let hex = diagram_theme_hex(dark);
    let base = if dark { Theme::dark() } else { Theme::modern() };
    let [label_bg, fill, border, text, edge, secondary, accent] = [
        hex.edge_label_bg,
        hex.node_fill,
        hex.node_border,
        hex.text,
        hex.edge,
        hex.secondary,
        hex.accent,
    ]
    .map(|color| move || color.clone());
    Theme {
        font_family: "Inter, \"Segoe UI\", system-ui, sans-serif".to_owned(),
        font_size: DIAGRAM_NATURAL_FONT_PX,
        background: svg_theme::DIAGRAM_CANVAS_BG.into(),
        edge_label_background: label_bg(),
        pie_stroke_color: label_bg(),
        primary_color: fill(),
        sequence_actor_fill: fill(),
        git_tag_label_background: fill(),
        primary_border_color: border(),
        cluster_border: border(),
        sequence_actor_border: border(),
        pie_outer_stroke_color: border(),
        primary_text_color: text(),
        text_color: text(),
        git_commit_label_color: text(),
        git_tag_label_color: text(),
        pie_title_text_color: text(),
        pie_section_text_color: text(),
        pie_legend_text_color: text(),
        line_color: edge(),
        sequence_actor_line: edge(),
        secondary_color: secondary(),
        sequence_note_fill: secondary(),
        git_commit_label_background: secondary(),
        sequence_activation_fill: secondary(),
        sequence_note_border: accent(),
        sequence_activation_border: accent(),
        git_tag_label_border: accent(),
        tertiary_color: hex.cluster.clone(),
        cluster_background: hex.cluster,
        pie_colors: hex.pie,
        ..base
    }
}

fn sage_layout_config() -> LayoutConfig {
    let mut cfg = LayoutConfig {
        node_spacing: 34.0,
        rank_spacing: 38.0,
        node_padding_x: 20.0,
        node_padding_y: 10.0,
        label_line_height: 1.35,
        ..Default::default()
    };
    cfg.pie.use_max_width = false;
    cfg.mindmap.use_max_width = false;
    cfg.gitgraph.use_max_width = false;
    cfg.c4.use_max_width = false;
    cfg
}

pub fn render_mermaid(source: &str, dark: bool) -> Result<RenderedDiagram, MermaidError> {
    if source.len() > MAX_INPUT_BYTES {
        return Err(MermaidError::InputTooLarge);
    }
    let header = first_header_line(source).ok_or(MermaidError::Empty)?;
    let kind = detect_mermaid_kind(source);
    let drawn = catch_unwind(AssertUnwindSafe(|| {
        draw_mermaid(source, header, kind, dark)
    }))
    .unwrap_or_else(|_| {
        let reason = "Diagram renderer failed on malformed input.";
        Err(MermaidError::Parse(reason.into()))
    })?;
    validate_diagram_svg(&drawn.svg, false).map_err(MermaidError::UnsafeSvg)?;
    Ok(drawn)
}

fn draw_mermaid(
    source: &str,
    header: &str,
    kind: Option<&'static str>,
    dark: bool,
) -> Result<RenderedDiagram, MermaidError> {
    let normalized = (kind == Some("Flowchart")).then(|| normalize::normalize_flowchart(source));
    let mut graph = parse_mermaid_strict(normalized.as_deref().unwrap_or(source))
        .map_err(|err| match kind {
            Some(_) => MermaidError::Parse(err.to_string()),
            None => {
                let name = header.split_whitespace().next().unwrap_or(header);
                MermaidError::Unsupported(name.to_owned())
            }
        })?
        .graph;
    normalize::normalize_parsed_graph(&mut graph);
    if graph.block.as_ref().and_then(|b| b.columns) > Some(MAX_BLOCK_COLUMNS) {
        return Err(MermaidError::Parse(format!(
            "Block diagram `columns` exceeds maximum cap ({MAX_BLOCK_COLUMNS})."
        )));
    }
    let (theme, cfg) = (sage_mermaid_theme(dark), sage_layout_config());
    let mut layout = compute_layout(&graph, &theme, &cfg);
    raster::tighten_graph_layout_bounds(&mut layout);
    let svg = svg_theme::inject_mermaid_theme_css(&render_svg(&layout, &theme, &cfg), dark);
    let (width, height) = parse_svg_dimensions(&svg);
    Ok(RenderedDiagram {
        width,
        height,
        kind: kind.unwrap_or(if graph.kind == DiagramKind::Flowchart {
            "Flowchart"
        } else {
            "Mermaid"
        }),
        text_boxes: text_extract::extract_layout_text_bounds(&layout),
        hit_index: hit_index::build_hit_index(&layout, &svg),
        svg: svg.into_bytes(),
    })
}

pub fn render_mermaid_svg(source: &str, dark: bool) -> Result<RenderedDiagram, MermaidError> {
    render_mermaid(source, dark)
}

pub fn render_svg_diagram(source: &str) -> Result<RenderedDiagram, MermaidError> {
    let svg = checked_svg(source, true)?;
    let (width, height) = parse_svg_dimensions(&svg);
    Ok(RenderedDiagram {
        svg: svg.into_bytes(),
        width,
        height,
        kind: "SVG",
        text_boxes: Vec::new(),
        hit_index: None,
    })
}

fn svg_natural_size(source: &str) -> Option<(f32, f32)> {
    let is_drawable = source.len() <= MAX_INPUT_BYTES && find_svg_open_tag(source).is_some();
    is_drawable.then(|| parse_svg_dimensions(source))
}

pub fn sanitize_svg(raw: &str) -> Result<String, MermaidError> {
    checked_svg(raw, false)
}

fn checked_svg(source: &str, is_raw_svg: bool) -> Result<String, MermaidError> {
    if source.len() > MAX_INPUT_BYTES {
        return Err(MermaidError::InvalidSvg(format!(
            "SVG diagram exceeds the {} KiB input limit.",
            MAX_INPUT_BYTES / 1024
        )));
    }
    let svg = source.trim();
    if svg.is_empty() {
        return Err(MermaidError::InvalidSvg("SVG diagram is empty.".into()));
    }
    if find_svg_open_tag(svg).is_none() {
        return Err(MermaidError::InvalidSvg(
            "SVG diagram must contain an `<svg>` element.".into(),
        ));
    }
    validate_diagram_svg(svg.as_bytes(), is_raw_svg).map_err(MermaidError::UnsafeSvg)?;
    Ok(ensure_svg_xmlns(svg))
}

#[cfg(test)]
mod tests;
