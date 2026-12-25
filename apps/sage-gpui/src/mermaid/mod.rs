//! Pure-Rust multi-diagram Mermaid & SVG engine, interactive `DiagramCanvas`,
//! and zero-overhead multi-format `ArtifactViewer` registry.

pub mod canvas;
mod canvas_header;
mod canvas_menu;
mod card;
mod diagram_stage;
pub mod export;
pub mod highlight;
pub mod hit_index;
mod hit_index_extract;
mod markdown;
pub mod normalize;
mod raster;
mod sanitize;
mod stage_callout;
pub mod stage_interactions;
mod svg_safe;
mod svg_theme;
pub mod text_extract;
pub mod text_overlay;
mod text_parse;
pub mod viewers;
mod viewport_pool;
mod viewport_raster;
mod zoom_controls;
pub mod zoom_pan;
pub mod zoom_stage;

use std::fmt;

use mermaid_rs_renderer::{
    DiagramKind, LayoutConfig, Theme, compute_layout, parse_mermaid_strict, render_svg,
};

pub use canvas::{
    DiagramCanvasOptions, DiagramCanvasState, DiagramMode, render_diagram_canvas,
    render_diagram_canvas_with_options, render_mermaid_card, render_svg_card,
};
pub use canvas_header::plain_diagram_error;
pub(crate) use canvas_menu::{
    DiagramActionsMenuSpec, DiagramDownloadKind, render_diagram_actions_menu,
};
pub use card::{
    DiagramCache, DiagramCacheKey, DiagramEntryState, MAX_CACHE_BYTES, diagram_cache_bytes,
    make_diagram_cache_key, measure_diagram_natural_size,
};
pub use export::{
    encode_bgra_png, export_diagram_png, export_diagram_png_from_source, export_diagram_svg,
    prepare_export_svg,
};
pub(crate) use markdown::is_text_drawing;
pub use markdown::{
    JumpAnchorSlot, SegmentedFindCtx, may_contain_diagram, needs_segments,
    render_markdown_with_mermaid, split_mermaid_blocks,
};
pub use normalize::{
    BOLD_SMALL_TEXT_SCALE_THRESHOLD, DIAGRAM_NATURAL_FONT_PX, DiagramDisplayLayout,
    DiagramThemeHex, LightboxOpenView, MAX_INLINE_DISPLAY_EDGE, MAX_INLINE_RASTER_PIXELS,
    MAX_LIGHTBOX_RASTER_PIXELS, MAX_SVG_DIMENSION, MIN_READABLE_FONT_PX,
    SUPERSAMPLE_SCALE_THRESHOLD, ViewportRasterPlan, ViewportRasterSpec,
    compute_diagram_display_layout, compute_inline_display_size, compute_inline_raster_size,
    compute_lightbox_open_view, compute_viewport_raster_plan, diagram_theme_hex,
    inject_mermaid_theme_css, inline_placeholder_height, normalize_mermaid_source,
    strip_edge_label_quotes,
};
pub use raster::{
    CachedDiagram, DiagramRasterSpec, VIEWPORT_CONTINUOUS_DEBOUNCE_MS, ViewportStageKey,
    bgra_to_render_image, downsample_bgra_2x_premultiplied, make_lightbox_hi_res_key,
    make_viewport_stage_key, rasterize_diagram_for_export, rasterize_diagram_for_inline,
    rasterize_diagram_for_lightbox, rasterize_diagram_for_viewport, viewport_crop_bucket,
    viewport_raster_debounce_ms, viewport_zoom_key,
};
pub use sanitize::{contains_local_or_unc_path, contains_unsafe_uri_or_path};
use svg_safe::{ensure_svg_xmlns, find_svg_open_tag, parse_svg_dimensions, validate_diagram_svg};
pub use text_extract::{
    DiagramTextOverlay, DiagramTextRun, MAX_NATIVE_TEXT_RUNS, NATIVE_TEXT_MIN_CSS_PX, TextAnchor,
    TextBaseline, extract_layout_text_bounds, split_shapes_and_text_runs,
};
pub use text_overlay::{
    ViewportImageCrop, compute_overlay_font_px, compute_run_paint_origin,
    cropped_image_display_box, map_svg_point_to_box, render_image_with_optional_overlay,
    render_native_text_overlay, resolve_overlay_font_weight, should_use_native_text_overlay,
};
pub use viewers::{
    ArtifactViewerInput, ArtifactViewerKind, ArtifactViewerOptions, render_artifact_viewer,
};
pub use viewport_pool::{
    ViewportRasterRequest, compute_artifact_stage_plan, release_all_viewport_rasters,
    release_viewport_raster, viewport_raster_for_stage, viewport_raster_pool_bytes,
};
pub use viewport_raster::{
    MAX_PARSED_SVG_CACHE_BYTES, PARSED_SVG_LRU_CAP, ParsedSvgCacheKey, cached_parsed_svg_bytes,
    clear_parsed_svg_cache, parsed_svg_cache_stats,
};
pub use zoom_pan::{DRAG_THRESHOLD_PX, ZoomPanState, artifact_stage_height};

pub const MAX_INPUT_BYTES: usize = 32 * 1024;
pub const MAX_DIAGRAMS_PER_MESSAGE: usize = 8;

const DIAGRAM_FONT: &str = "Inter, \"Segoe UI\", system-ui, sans-serif";

/// Rendered SVG payload and intrinsic canvas dimensions.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedDiagram {
    pub svg: Vec<u8>,
    pub width: f32,
    pub height: f32,
    pub kind: &'static str,
    pub text_boxes: Vec<(f32, f32, f32, f32)>,
    pub hit_index: Option<std::sync::Arc<hit_index::DiagramHitIndex>>,
}

/// Typed errors produced by the pure-Rust Mermaid renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MermaidError {
    InputTooLarge,
    Empty,
    Unsupported(String),
    UnsafeSvg(String),
    Parse(String),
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
            Self::UnsafeSvg(msg) => write!(f, "{msg}"),
            Self::Parse(msg) => write!(f, "Mermaid parse error: {msg}"),
        }
    }
}

impl std::error::Error for MermaidError {}

/// Segment of an assistant Markdown document split around fenced `mermaid` and `svg` blocks and
/// fenced text drawings, which keep their fence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownSegment {
    Prose(String),
    Drawing(String),
    Mermaid(String),
    Svg(String),
}

fn set_all(targets: &mut [&mut String], val: &str) {
    for target in targets {
        val.clone_into(target);
    }
}

fn sage_mermaid_theme(dark: bool) -> Theme {
    let hex = diagram_theme_hex(dark);
    let mut t = if dark { Theme::dark() } else { Theme::modern() };
    t.font_family = DIAGRAM_FONT.to_owned();
    t.font_size = 14.0;
    t.background = normalize::DIAGRAM_CANVAS_BG.into();
    set_all(
        &mut [&mut t.edge_label_background, &mut t.pie_stroke_color],
        &hex.edge_label_bg,
    );
    set_all(
        &mut [
            &mut t.primary_color,
            &mut t.sequence_actor_fill,
            &mut t.git_tag_label_background,
        ],
        &hex.node_fill,
    );
    set_all(
        &mut [
            &mut t.primary_border_color,
            &mut t.cluster_border,
            &mut t.sequence_actor_border,
            &mut t.pie_outer_stroke_color,
        ],
        &hex.node_border,
    );
    set_all(
        &mut [
            &mut t.primary_text_color,
            &mut t.text_color,
            &mut t.git_commit_label_color,
            &mut t.git_tag_label_color,
        ],
        &hex.text,
    );
    set_all(
        &mut [
            &mut t.pie_title_text_color,
            &mut t.pie_section_text_color,
            &mut t.pie_legend_text_color,
        ],
        &hex.text,
    );
    set_all(
        &mut [&mut t.line_color, &mut t.sequence_actor_line],
        &hex.edge,
    );
    set_all(
        &mut [
            &mut t.secondary_color,
            &mut t.sequence_note_fill,
            &mut t.git_commit_label_background,
        ],
        &hex.secondary,
    );
    set_all(
        &mut [
            &mut t.sequence_note_border,
            &mut t.sequence_activation_border,
            &mut t.git_tag_label_border,
        ],
        &hex.accent,
    );
    t.tertiary_color = hex.cluster.clone();
    t.cluster_background = hex.cluster;
    t.sequence_activation_fill = hex.secondary;
    t.pie_colors = hex.pie;
    t
}

fn sage_layout_config() -> LayoutConfig {
    let mut cfg = LayoutConfig {
        node_padding_x: 34.0,
        node_padding_y: 18.0,
        ..Default::default()
    };
    cfg.pie.use_max_width = false;
    cfg.mindmap.use_max_width = false;
    cfg.gitgraph.use_max_width = false;
    cfg.c4.use_max_width = false;
    cfg
}

fn first_header_line(raw: &str) -> Option<&str> {
    let mut in_fm = false;
    for line in raw.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line == "---" {
            in_fm = !in_fm;
            continue;
        }
        if in_fm || line.starts_with("%%") {
            continue;
        }
        let body = line.split("%%").next().unwrap_or("").trim();
        if !body.is_empty() {
            return Some(body);
        }
    }
    None
}

/// Detects the human-readable Mermaid diagram kind from the first active header line.
/// Rejects ASCII / box-drawing diagrams and prose lines that are not valid Mermaid headers.
pub fn detect_mermaid_kind(raw: &str) -> Option<&'static str> {
    let header = first_header_line(raw)?;
    if header.contains("+---")
        || header
            .chars()
            .any(|c| matches!(c, '┌' | '┐' | '└' | '┘' | '│' | '─' | '┼' | '┬' | '┴'))
    {
        return None;
    }
    let lower = header.to_ascii_lowercase();
    let tok = lower.split(|c: char| !c.is_ascii_alphanumeric()).next()?;
    if matches!(tok, "flowchart" | "graph") {
        let rest = lower[tok.len()..].trim_start();
        if rest.starts_with(':') {
            return None;
        }
        if let Some(dir) = rest.split_whitespace().next() {
            let dir_clean = dir.trim_end_matches(';');
            if !matches!(dir_clean, "td" | "tb" | "lr" | "rl" | "bt") {
                return None;
            }
        }
    }
    Some(match tok {
        "flowchart" | "graph" => "Flowchart",
        "sequencediagram" => "Sequence",
        "classdiagram" => "Class",
        "statediagram" => "State",
        "erdiagram" => "ER",
        "gantt" => "Gantt",
        "pie" => "Pie",
        "gitgraph" => "GitGraph",
        "mindmap" => "Mindmap",
        "timeline" => "Timeline",
        "journey" => "Journey",
        "xychart" => "XYChart",
        "quadrantchart" => "Quadrant",
        "sankey" => "Sankey",
        "architecture" => "Architecture",
        "block" => "Block",
        "c4" | "c4context" | "c4container" | "c4component" | "c4dynamic" | "c4deployment" => "C4",
        "kanban" => "Kanban",
        "packet" => "Packet",
        "radar" => "Radar",
        "treemap" => "Treemap",
        "requirementdiagram" | "zenuml" => "Mermaid",
        _ => return None,
    })
}

/// Returns `true` when `raw` starts with any supported Mermaid diagram header.
pub fn is_supported_mermaid_header(raw: &str) -> bool {
    detect_mermaid_kind(raw).is_some()
}

const MAX_BLOCK_COLUMNS: usize = 256;

/// Parses and renders a Mermaid diagram to validated UTF-8 SVG bytes.
pub fn render_mermaid(source: &str, dark: bool) -> Result<RenderedDiagram, MermaidError> {
    if source.len() > MAX_INPUT_BYTES {
        return Err(MermaidError::InputTooLarge);
    }
    let header = first_header_line(source).ok_or(MermaidError::Empty)?;
    let detected_kind = detect_mermaid_kind(source);
    let normalized = normalize_mermaid_source(source, detected_kind == Some("Flowchart"));
    let (svg, fallback_kind, text_boxes, hit_index) =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut parsed = parse_mermaid_strict(&normalized).map_err(|err| {
                if detected_kind.is_none() {
                    let tok = header.split_whitespace().next().unwrap_or(header);
                    MermaidError::Unsupported(tok.to_owned())
                } else {
                    MermaidError::Parse(err.to_string())
                }
            })?;
            normalize::normalize_parsed_graph(&mut parsed.graph);
            if parsed.graph.block.as_ref().and_then(|b| b.columns) > Some(MAX_BLOCK_COLUMNS) {
                return Err(MermaidError::Parse(format!(
                    "Block diagram `columns` exceeds maximum cap ({MAX_BLOCK_COLUMNS})."
                )));
            }
            let (theme, cfg) = (sage_mermaid_theme(dark), sage_layout_config());
            let mut layout = compute_layout(&parsed.graph, &theme, &cfg);
            raster::tighten_graph_layout_bounds(&mut layout);
            let text_boxes = text_extract::extract_layout_text_bounds(&layout);
            let svg = inject_mermaid_theme_css(&render_svg(&layout, &theme, &cfg), dark);
            let hit_index = hit_index::build_hit_index_for_svg(&layout, &svg);
            let fb = if parsed.graph.kind == DiagramKind::Flowchart {
                "Flowchart"
            } else {
                "Mermaid"
            };
            Ok::<_, MermaidError>((svg, fb, text_boxes, hit_index))
        }))
        .unwrap_or_else(|_| {
            Err(MermaidError::Parse(
                "Diagram renderer failed on malformed input.".into(),
            ))
        })?;
    validate_diagram_svg(svg.as_bytes(), false).map_err(MermaidError::UnsafeSvg)?;
    let (width, height) = parse_svg_dimensions(&svg);
    let kind = detect_mermaid_kind(source).unwrap_or(fallback_kind);
    let svg = svg.into_bytes();
    Ok(RenderedDiagram {
        svg,
        width,
        height,
        kind,
        text_boxes,
        hit_index,
    })
}

/// Convenience entrypoint returning a displayable error string for UI callers.
pub fn render_mermaid_svg(source: &str, dark: bool) -> Result<RenderedDiagram, String> {
    render_mermaid(source, dark).map_err(|e| e.to_string())
}

/// Validates and prepares a raw fenced `svg` diagram block for GPU rasterization.
pub fn render_svg_diagram(source: &str) -> Result<RenderedDiagram, String> {
    if source.len() > MAX_INPUT_BYTES {
        return Err(format!(
            "SVG diagram exceeds the {} KiB input limit.",
            MAX_INPUT_BYTES / 1024
        ));
    }
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return Err("SVG diagram is empty.".into());
    }
    if find_svg_open_tag(trimmed).is_none() {
        return Err("SVG diagram must contain an `<svg>` element.".into());
    }
    validate_diagram_svg(trimmed.as_bytes(), true)?;
    let normalized = ensure_svg_xmlns(trimmed);
    let (width, height) = parse_svg_dimensions(&normalized);
    Ok(RenderedDiagram {
        svg: normalized.into_bytes(),
        width,
        height,
        kind: "SVG",
        text_boxes: Vec::new(),
        hit_index: None,
    })
}

/// Validates and normalizes an SVG payload for safe rendering or export.
/// Fails closed on `<script>`, `<foreignObject>`, `on*` handlers, `javascript:`, `file://`, and UNC paths.
pub fn sanitize_svg(raw: &str) -> Result<String, String> {
    if raw.len() > MAX_INPUT_BYTES {
        return Err(format!(
            "SVG diagram exceeds the {} KiB input limit.",
            MAX_INPUT_BYTES / 1024
        ));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("SVG diagram is empty.".into());
    }
    if find_svg_open_tag(trimmed).is_none() {
        return Err("SVG diagram must contain an `<svg>` element.".into());
    }
    validate_diagram_svg(trimmed.as_bytes(), false)?;
    Ok(ensure_svg_xmlns(trimmed))
}

/// Strips `<script>`, `<foreignObject>`, and inline `on*` attributes from an SVG string,
/// then validates fail-closed against `file://`, UNC paths, `javascript:`, and unsafe SVG tags.
pub fn strip_and_sanitize_svg(raw: &str) -> Result<String, String> {
    if contains_unsafe_uri_or_path(raw) {
        return Err("SVG blocked unsafe URI or local/UNC path.".into());
    }
    let stripped = sanitize::strip_unsafe_svg_markup(raw);
    sanitize_svg(&stripped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_multi_diagram_mermaid_in_dark_and_light() {
        let cases: &[(&str, &str, &str)] = &[
            (
                "flowchart TD\nA[Start] --> B{Check}\nB -->|Yes| C((Done))",
                "Flowchart",
                "Start",
            ),
            (
                "sequenceDiagram\nparticipant U as User\nparticipant S as Server\nU->>S: Login\nS-->>U: 200 OK",
                "Sequence",
                "Login",
            ),
            (
                "classDiagram\nAnimal <|-- Duck\nAnimal : +int age\nDuck : +swim()",
                "Class",
                "Duck",
            ),
            (
                "stateDiagram-v2\n[*] --> Idle\nIdle --> Running : start\nRunning --> [*]",
                "State",
                "Running",
            ),
            (
                "erDiagram\nCUSTOMER ||--o{ ORDER : places\nCUSTOMER {\n  string id\n}",
                "ER",
                "CUSTOMER",
            ),
            (
                "gantt\ntitle Release\ndateFormat YYYY-MM-DD\nsection Core\nBuild :a1, 2025-01-01, 5d",
                "Gantt",
                "Build",
            ),
            (
                "pie showData\ntitle Runtime\n\"Rust\" : 80\n\"SQL\" : 20",
                "Pie",
                "Rust",
            ),
            (
                "mindmap\n  root((Sage))\n    Agent\n    Editor",
                "Mindmap",
                "Editor",
            ),
            (
                "gitGraph\n  commit id:\"C0\"\n  branch feat\n  checkout feat\n  commit id:\"F1\"\n  checkout main\n  merge feat",
                "GitGraph",
                "C0",
            ),
            (
                "flowchart TD\nA[\"<script>x</script>\"] --> B[1 & 2]",
                "Flowchart",
                "&lt;script&gt;",
            ),
        ];
        for &(src, kind, needle) in cases {
            assert!(is_supported_mermaid_header(src));
            for dark in [true, false] {
                let d = render_mermaid_svg(src, dark).expect("diagram should render");
                assert_eq!(d.kind, kind);
                assert!(d.width > 0.0 && d.height > 0.0 && d.width <= MAX_SVG_DIMENSION);
                let svg = String::from_utf8(d.svg).expect("utf-8");
                assert!(svg.starts_with("<svg ") && svg.ends_with("</svg>"));
                assert!(svg.contains(needle) && !svg.contains("<script>"));
                let hex = diagram_theme_hex(dark);
                let expects_node_fill = matches!(kind, "Flowchart" | "Sequence");
                if expects_node_fill {
                    assert!(
                        svg.contains(&hex.node_fill),
                        "{kind} (dark={dark}) must emit node_fill token {}",
                        hex.node_fill
                    );
                }
                if kind != "Mindmap" {
                    assert!(
                        svg.contains(&hex.text),
                        "{kind} (dark={dark}) must emit foreground text token {}",
                        hex.text
                    );
                }
                assert!(
                    svg.contains("font-weight=\"500\""),
                    "{kind} (dark={dark}) must emit font-weight=\"500\" on <text> elements"
                );
            }
        }
    }

    #[test]
    fn validates_raw_svg_and_blocks_unsafe_payloads() {
        let ok = render_svg_diagram(
            "<svg viewBox=\"0 0 320 180\"><rect width=\"320\" height=\"180\"/></svg>",
        )
        .unwrap();
        assert_eq!((ok.kind, ok.width, ok.height), ("SVG", 320.0, 180.0));
        assert!(
            String::from_utf8(ok.svg)
                .unwrap()
                .contains("xmlns=\"http://www.w3.org/2000/svg\"")
        );
        let preserved = render_svg_diagram("<svg width=\"8000\" height=\"4000\"></svg>").unwrap();
        assert_eq!((preserved.width, preserved.height), (8000.0, 4000.0));
        let clamped = render_svg_diagram("<svg width=\"32768\" height=\"16384\"></svg>").unwrap();
        assert_eq!((clamped.width, clamped.height), (16384.0, 8192.0));

        for bad in [
            "not svg",
            "<svg><script>alert(1)</script></svg>",
            "<svg><image xlink:href=\"file:///etc/passwd\"/></svg>",
            "<svg><use href=\"\\\\evil\\share\\p\"/></svg>",
            "<svg><a href=\"https://evil.example\"><rect/></a></svg>",
            "<svg><foreignObject><div>x</div></foreignObject></svg>",
            "<svg xmlns:s=\"http://www.w3.org/2000/svg\"><s:use xlink:href=\"#a\"/></svg>",
            "<svg xmlns:x=\"http://www.w3.org/2000/svg\"><x:image href=\"file:///etc/passwd\"/></svg>",
            "<svg xmlns:x=\"http://www.w3.org/2000/svg\"><x:image href=\"#local\"/></svg>",
            "<svg><defs><mask id=\"m1\"><rect width=\"10\" height=\"10\" mask=\"url(#m2)\"/></mask><mask id=\"m2\"><rect width=\"10\" height=\"10\"/></mask></defs><rect width=\"10\" height=\"10\" mask=\"url(#m1)\"/></svg>",
            "<svg><style>g { opacity: 0.9; }</style><g><rect width=\"10\" height=\"10\"/></g></svg>",
            "<svg><style><![CDATA[/*</style*/ g{opacity:.9}]]></style><g/></svg>",
            "<svg><g id=\" style='x'\" style=\"&#111;pacity:.9\"><rect width=\"10\" height=\"10\"/></g></svg>",
            "<svg><g opacity=\".9\"><style><style></style></style><rect width=\"10\" height=\"10\"/></g></svg>",
            "<svg xmlns:s=\"http://www.w3.org/2000/svg\"><s:style></s:style><use href=\"#a0\"/><style></style></svg>",
            "<svg><g style=\"&#111;pacity:.9\"><rect width=\"10\" height=\"10\"/></g></svg>",
            "<svg><g style=\"\\6f pacity:.9\"><rect width=\"10\" height=\"10\"/></g></svg>",
            "<svg width=\"100\" height=\"100\"><svg width=\"9\" height=\"9\"><rect width=\"1000\" height=\"1000\"/></svg></svg>",
            "<svg><defs><marker id=\"m1\"><path d=\"M0 0 L1 1\" marker-mid=\"url(#m2)\"/></marker></defs></svg>",
            "<svg><g opacity=\".9\"><rect width=\"10\" height=\"10\" opacity=\".9\"/></g></svg>",
            "<svg><g opacity=\".9\"><g opacity=\".9\"><rect width=\"10\" height=\"10\"/></g></g></svg>",
        ] {
            assert!(render_svg_diagram(bad).is_err(), "must reject {bad}");
        }
        let nested_opacity = format!(
            "<svg>{}<rect width=\"10000\" height=\"10000\"/>{}</svg>",
            "<g opacity=\".9\">".repeat(200),
            "</g>".repeat(200)
        );
        assert!(render_svg_diagram(&nested_opacity).is_err());
        assert!(matches!(
            render_mermaid("flowchart LR\nA-->B\nclick A \"file:///etc/passwd\"", true),
            Err(MermaidError::UnsafeSvg(_))
        ));
    }

    #[test]
    fn enforces_bounds_and_splits_mermaid_and_svg_fences() {
        let big = format!("flowchart TD\n{}", "A --> B\n".repeat(5000));
        assert!(matches!(
            render_mermaid(&big, true),
            Err(MermaidError::InputTooLarge)
        ));
        assert!(matches!(
            render_mermaid("  \n%% only\n", true),
            Err(MermaidError::Empty)
        ));
        assert!(matches!(
            render_mermaid("unknownChart\nfoo: bar", false),
            Err(MermaidError::Unsupported(_))
        ));
        for malformed in [
            "architecture-beta\nservice a] b[",
            "architecture-beta\nservice )(",
            "block-beta\ncolumns 100000000000\na",
            "block-beta\ncolumns 4000000000\na",
            "block-beta\ncolumnsx 100000000000\na",
            "block-beta\ncolumns: 100000000000\na",
            "block-beta\ncolumns\"%%\" 100000000000\na",
        ] {
            assert!(
                render_mermaid(malformed, true).is_err(),
                "malformed mermaid must return Err without panicking: {malformed}"
            );
        }
        assert!(!is_supported_mermaid_header("pipeline\nstep: 1"));

        let md = "Intro\n```mermaid\nflowchart TD\nA --> B\n```\nMid\n```svg\n<svg viewBox=\"0 0 10 10\"></svg>\n```\nOutro\n";
        let segs = split_mermaid_blocks(md);
        assert!(needs_segments(&segs));
        assert_eq!(
            segs,
            vec![
                MarkdownSegment::Prose("Intro\n".into()),
                MarkdownSegment::Mermaid("flowchart TD\nA --> B\n".into()),
                MarkdownSegment::Prose("Mid\n".into()),
                MarkdownSegment::Svg("<svg viewBox=\"0 0 10 10\"></svg>\n".into()),
                MarkdownSegment::Prose("Outro\n".into()),
            ]
        );
        assert!(!needs_segments(&split_mermaid_blocks(
            "```svg\n<svg></svg>"
        )));
        assert!(!needs_segments(&split_mermaid_blocks(
            "````md\n```svg\n<svg></svg>\n```\n````\n"
        )));
        let ten = "```mermaid\nflowchart TD\nA --> B\n```\n```svg\n<svg></svg>\n```\n".repeat(5);
        assert_eq!(
            split_mermaid_blocks(&ten)
                .iter()
                .filter(|s| matches!(s, MarkdownSegment::Mermaid(_) | MarkdownSegment::Svg(_)))
                .count(),
            MAX_DIAGRAMS_PER_MESSAGE
        );
    }
}
