pub mod canvas;
mod canvas_header;
mod canvas_menu;
mod card;
mod chosen_zoom;
pub mod export;
mod finished;
pub mod highlight;
pub mod hit_index;
mod hit_index_extract;
mod markdown;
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
pub(crate) use canvas_header::menu_button;
pub(crate) use canvas_menu::DiagramMenu;
pub(crate) use card::cached_diagram;
pub use card::{
    DiagramCache, DiagramCacheKey, DiagramEntryState, MAX_CACHE_BYTES, diagram_cache_bytes,
    diagram_cache_memory_stat, known_diagram_size, make_diagram_cache_key,
};
pub(crate) use export::SavedPicture;
pub use export::prepare_export_svg;
pub use finished::DiagramId;
pub(crate) use markdown::is_text_drawing;
pub(crate) use markdown::{ChatMarkdown, answer_segments};
pub use markdown::{JumpAnchorSlot, needs_segments, split_mermaid_blocks};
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
pub const MAX_DIAGRAMS_PER_MESSAGE: usize = 8;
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownSegment {
    Prose(String),
    Drawing(String),
    Mermaid(String),
    Svg(String),
}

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
    let mut in_front_matter = false;
    raw.lines().find_map(|line| {
        if line.trim() == "---" {
            in_front_matter = !in_front_matter;
            return None;
        }
        let body = line.split("%%").next()?.trim();
        (!in_front_matter && !body.is_empty()).then_some(body)
    })
}

pub fn detect_mermaid_kind(raw: &str) -> Option<&'static str> {
    let header = first_header_line(raw)?;
    if header.contains("+---") || header.contains(['┌', '┐', '└', '┘', '│', '─', '┼', '┬', '┴'])
    {
        return None;
    }
    let lower = header.to_ascii_lowercase();
    let name = lower.split(|c: char| !c.is_ascii_alphanumeric()).next()?;
    Some(match name {
        "flowchart" | "graph" => {
            let rest = lower[name.len()..].trim_start();
            let direction = rest.split_whitespace().next().unwrap_or("td");
            let direction = direction.trim_end_matches(';');
            if !matches!(direction, "td" | "tb" | "lr" | "rl" | "bt") {
                return None;
            }
            "Flowchart"
        }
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

pub fn is_supported_mermaid_header(raw: &str) -> bool {
    detect_mermaid_kind(raw).is_some()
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

pub fn render_mermaid_svg(source: &str, dark: bool) -> Result<RenderedDiagram, String> {
    render_mermaid(source, dark).map_err(|e| e.to_string())
}

pub fn render_svg_diagram(source: &str) -> Result<RenderedDiagram, String> {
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

pub fn sanitize_svg(raw: &str) -> Result<String, String> {
    checked_svg(raw, false)
}

fn checked_svg(source: &str, is_raw_svg: bool) -> Result<String, String> {
    if source.len() > MAX_INPUT_BYTES {
        return Err(format!(
            "SVG diagram exceeds the {} KiB input limit.",
            MAX_INPUT_BYTES / 1024
        ));
    }
    let svg = source.trim();
    if svg.is_empty() {
        return Err("SVG diagram is empty.".into());
    }
    if find_svg_open_tag(svg).is_none() {
        return Err("SVG diagram must contain an `<svg>` element.".into());
    }
    validate_diagram_svg(svg.as_bytes(), is_raw_svg)?;
    Ok(ensure_svg_xmlns(svg))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_diagram_renders_with_its_text_escaped() {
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
                assert!(d.width > 0.0 && d.height > 0.0 && d.width <= svg_safe::MAX_SVG_DIMENSION);
                let svg = String::from_utf8(d.svg).expect("utf-8");
                assert!(svg.starts_with("<svg ") && svg.ends_with("</svg>"));
                assert!(svg.contains(needle) && !svg.contains("<script>"));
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
