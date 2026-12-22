//! Typed zero-overhead multi-format `ArtifactViewer` registry dispatched on `ArtifactViewerInput`.

pub mod code;
pub mod csv;
mod csv_parse;
pub mod html;
mod html_sandbox;
pub mod html_thumb_cache;
pub mod markdown;
pub mod media;
mod media_av;

use gpui::{AnyElement, App, Entity, IntoElement, RenderOnce, ViewElement, Window};

use super::canvas::{DiagramCanvasOptions, render_diagram_canvas_with_options};
use super::viewport_pool::{release_all_viewport_rasters, viewport_raster_pool_bytes};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

pub use code::render_code_viewer;
pub use csv::{
    CsvSort, CsvTable, SortDirection, parse_csv, render_csv_viewer, sort_and_filter_rows,
};
pub use html::{
    ARTIFACT_TOKEN_HEADER, EphemeralHtmlServer, HtmlLivePreview, SANDBOX_HTTP_CSP,
    SANDBOX_META_CSP, inject_sandbox_csp_with_theme, render_html_preview, sage_theme_tokens_css,
    should_show_boot_placeholder, validate_html_artifact,
};
pub use html_thumb_cache::{
    HtmlThumbCache, HtmlThumbKey, MAX_HTML_THUMB_ENTRIES, MAX_HTML_THUMB_ENTRY_BYTES,
    MAX_HTML_THUMB_TOTAL_BYTES,
};
pub use markdown::{TocHeading, extract_markdown_toc, render_markdown_viewer};
pub use media::{
    format_media_duration, render_audio_viewer, render_image_viewer, render_video_viewer,
    validate_safe_media_url,
};

/// Canonical artifact viewer kind matching `sage-db` `ArtifactKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArtifactViewerKind {
    Mermaid,
    Svg,
    Markdown,
    Html,
    Csv,
    Code,
    Image,
    Audio,
    Video,
}

impl ArtifactViewerKind {
    /// Parses a persisted or wire artifact kind string into a typed `ArtifactViewerKind`.
    pub fn from_kind_str(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mermaid" | "mmd" => Self::Mermaid,
            "svg" => Self::Svg,
            "html" | "htm" => Self::Html,
            "csv" | "tsv" | "table" => Self::Csv,
            "code" | "source" => Self::Code,
            "image" | "img" | "png" | "jpg" | "jpeg" | "webp" | "gif" => Self::Image,
            "audio" | "mp3" | "wav" | "ogg" | "flac" => Self::Audio,
            "video" | "mp4" | "webm" | "mov" => Self::Video,
            _ => Self::Markdown,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Mermaid => "Mermaid",
            Self::Svg => "SVG",
            Self::Markdown => "Markdown",
            Self::Html => "HTML",
            Self::Csv => "CSV",
            Self::Code => "Code",
            Self::Image => "Image",
            Self::Audio => "Audio",
            Self::Video => "Video",
        }
    }
}

/// Typed input dispatched by `render_artifact_viewer` with zero idle resource allocation.
/// HTML is not here: its live sandbox is owned by the host pane (see [`HtmlLivePreview`]).
#[derive(Debug, Clone)]
pub enum ArtifactViewerInput<'a> {
    Mermaid {
        source: &'a str,
    },
    Svg {
        source: &'a str,
    },
    Markdown {
        source: &'a str,
    },
    Csv {
        source: &'a str,
        delimiter: Option<char>,
    },
    Code {
        source: &'a str,
        language: &'a str,
    },
    Image {
        label: &'a str,
        bytes: Option<&'a [u8]>,
        data_url: Option<&'a str>,
        mime: Option<&'a str>,
        dimensions: Option<(u32, u32)>,
    },
    Audio {
        title: &'a str,
        format: &'a str,
        duration_secs: Option<f32>,
        byte_len: Option<usize>,
        source_url: Option<&'a str>,
    },
    Video {
        title: &'a str,
        format: &'a str,
        duration_secs: Option<f32>,
        dimensions: Option<(u32, u32)>,
        byte_len: Option<usize>,
        source_url: Option<&'a str>,
    },
}

impl ArtifactViewerInput<'_> {
    pub const fn kind(&self) -> ArtifactViewerKind {
        match self {
            Self::Mermaid { .. } => ArtifactViewerKind::Mermaid,
            Self::Svg { .. } => ArtifactViewerKind::Svg,
            Self::Markdown { .. } => ArtifactViewerKind::Markdown,
            Self::Csv { .. } => ArtifactViewerKind::Csv,
            Self::Code { .. } => ArtifactViewerKind::Code,
            Self::Image { .. } => ArtifactViewerKind::Image,
            Self::Audio { .. } => ArtifactViewerKind::Audio,
            Self::Video { .. } => ArtifactViewerKind::Video,
        }
    }
}

/// Shared layout/identity options for rendering any artifact viewer.
#[derive(Debug, Clone)]
pub struct ArtifactViewerOptions {
    pub id: String,
    pub title: String,
    pub inline_in_chat: bool,
}

impl ArtifactViewerOptions {
    pub fn artifact_pane(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            inline_in_chat: false,
        }
    }

    pub fn inline_chat(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            inline_in_chat: true,
        }
    }
}

struct ReleaseViewportRastersOnRender(AnyElement);

impl RenderOnce for ReleaseViewportRastersOnRender {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        release_all_viewport_rasters(cx);
        self.0
    }
}

fn maybe_release_artifact_viewport(inline_in_chat: bool, el: AnyElement) -> AnyElement {
    if !inline_in_chat && viewport_raster_pool_bytes() > 0 {
        ViewElement::new(ReleaseViewportRastersOnRender(el)).into_any_element()
    } else {
        el
    }
}

/// Dispatches `ArtifactViewerInput` to its dedicated pure/modular GPUI viewer.
pub fn render_artifact_viewer(
    input: ArtifactViewerInput<'_>,
    opts: ArtifactViewerOptions,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    let inline = opts.inline_in_chat;
    match input {
        ArtifactViewerInput::Mermaid { source } => {
            let canvas_opts = if inline {
                DiagramCanvasOptions::inline_chat(opts.id, source, false)
            } else {
                DiagramCanvasOptions::artifact_pane(opts.id, source, false, &opts.title)
            };
            render_diagram_canvas_with_options(canvas_opts, state, p)
        }
        ArtifactViewerInput::Svg { source } => {
            let canvas_opts = if inline {
                DiagramCanvasOptions::inline_chat(opts.id, source, true)
            } else {
                DiagramCanvasOptions::artifact_pane(opts.id, source, true, &opts.title)
            };
            render_diagram_canvas_with_options(canvas_opts, state, p)
        }
        ArtifactViewerInput::Markdown { source } => maybe_release_artifact_viewport(
            inline,
            render_markdown_viewer(opts.id, opts.title, source, state, p),
        ),
        ArtifactViewerInput::Csv { source, delimiter } => maybe_release_artifact_viewport(
            inline,
            render_csv_viewer(opts.id, opts.title, source, delimiter, state, p),
        ),
        ArtifactViewerInput::Code { source, language } => maybe_release_artifact_viewport(
            inline,
            render_code_viewer(opts.id, opts.title, source, language, Some(480.0), state, p),
        ),
        ArtifactViewerInput::Image {
            label,
            bytes,
            data_url,
            mime,
            dimensions,
        } => maybe_release_artifact_viewport(
            inline,
            render_image_viewer(opts.id, label, bytes, data_url, mime, dimensions, state, p),
        ),
        ArtifactViewerInput::Audio {
            title,
            format,
            duration_secs,
            byte_len,
            source_url,
        } => maybe_release_artifact_viewport(
            inline,
            render_audio_viewer(
                opts.id,
                title,
                format,
                duration_secs,
                byte_len,
                source_url,
                state,
                p,
            ),
        ),
        ArtifactViewerInput::Video {
            title,
            format,
            duration_secs,
            dimensions,
            byte_len,
            source_url,
        } => maybe_release_artifact_viewport(
            inline,
            render_video_viewer(
                opts.id,
                title,
                format,
                duration_secs,
                dimensions,
                byte_len,
                source_url,
                state,
                p,
            ),
        ),
    }
}
