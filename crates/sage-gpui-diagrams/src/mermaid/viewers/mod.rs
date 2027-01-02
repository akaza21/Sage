mod code;
mod csv;
mod csv_chart;
mod csv_parse;
mod csv_stats;
pub mod html;
mod html_http;
pub mod html_media;
pub mod html_runtime_assets;
mod html_sandbox;
pub use sage_gpui_core::html_thumb_cache;
mod media;
mod media_av;
mod media_chrome;
mod media_decode;
mod media_load;
mod media_spatial;

use std::rc::Rc;

use gpui::{
    AnyElement, App, Div, Entity, FontWeight, IntoElement, ParentElement as _, Pixels, Point,
    RenderOnce, SharedString, Styled as _, ViewElement, Window, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use sage_core::artifacts::{ArtifactAnnotation, SpatialAnchor};

use self::code::CodeViewer;
use self::csv::CsvViewer;
use self::media::ImageViewer;
use self::media_av::render_media_card;
use super::canvas::render_diagram_canvas;
use super::export::{export_raw_bytes, sanitize_filename_stem};
use super::viewport_pool::{release_artifact_viewport_rasters, viewport_raster_pool_bytes};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{copy_and_toast, ghost_icon_button, words};

pub(crate) use csv_parse::compare_cells;
pub use csv_parse::{CsvSort, CsvTable, SortDirection, parse_csv, sort_and_filter_rows};
pub use csv_stats::{
    CsvChartData, CsvNumericStats, MAX_CSV_CHART_ROWS, build_csv_chart_series,
    compute_numeric_stats, detect_csv_chart_defaults, serialize_csv_as_json,
};
pub use html::{
    ARTIFACT_TOKEN_HEADER, EphemeralHtmlServer, HtmlLivePreview, HtmlRevisionUpdate,
    build_sandbox_csp, inject_sandbox_csp_with_options, inject_sandbox_csp_with_theme,
    render_html_preview, validate_html_artifact,
};
pub use html_media::{
    ALLOWED_AUDIO_MIMES, ALLOWED_VIDEO_MIMES, MAX_MEDIA_BLOB_BYTES, MAX_MEDIA_RANGE_SLICE_BYTES,
    MediaBlob, MediaRangeResponse, allowlisted_media_mime, build_media_player_html,
    extension_for_media_mime, is_data_url_prefix, is_playable_media_source,
    load_media_blob_for_source, parse_byte_range,
};
pub use html_runtime_assets::{
    CHARTS_ASSET, PREACT_HTM_ASSET, RUNTIME_ASSETS, RuntimeAsset, SANDBOX_LIB_FILES,
    SANDBOX_LIB_PREFIX, UI_CSS_ASSET, offline_runtime_total_bytes, resolve_runtime_asset,
};
pub use html_thumb_cache::{
    HtmlThumbCache, HtmlThumbKey, MAX_HTML_THUMB_ENTRIES, MAX_HTML_THUMB_ENTRY_BYTES,
    MAX_HTML_THUMB_TOTAL_BYTES,
};
pub use media_av::{
    MediaLivePreview, MediaPlayToggle, render_media_card_with_slot, validate_safe_media_url,
};
pub use media_load::load_media_image_raw;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagramViewerError {
    InvalidInput(String),
    UnsafeSource(String),
    Media(String),
    Sandbox(String),
    Io(String),
}

impl std::fmt::Display for DiagramViewerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidInput(msg)
            | Self::UnsafeSource(msg)
            | Self::Media(msg)
            | Self::Sandbox(msg)
            | Self::Io(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for DiagramViewerError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
}

#[derive(Clone)]
pub struct MediaGalleryItem {
    pub id: String,
    pub title: String,
    pub lang: String,
    pub content: String,
    pub selected: bool,
}

pub type SpatialCreateCb = Rc<dyn Fn(SpatialAnchor, Point<Pixels>, &mut Window, &mut App)>;
pub type MediaIdActionCb = Rc<dyn Fn(String, &mut Window, &mut App)>;

#[derive(Clone)]
pub struct MediaArtifactContext {
    pub artifact_id: String,
    pub spatial_notes: Vec<ArtifactAnnotation>,
    pub gallery_items: Vec<MediaGalleryItem>,
    pub on_spatial_create: SpatialCreateCb,
    pub on_spatial_focus: MediaIdActionCb,
    pub on_select_gallery_artifact: MediaIdActionCb,
}

pub struct ArtifactFile {
    pub id: String,
    pub title: String,
    pub text: SharedString,
    pub language: String,
    pub state: Entity<WorkbenchState>,
    pub palette: SagePalette,
    pub media_ctx: Option<MediaArtifactContext>,
}

struct ReleaseViewportRastersOnRender(AnyElement);

impl RenderOnce for ReleaseViewportRastersOnRender {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        if viewport_raster_pool_bytes() > 0 {
            release_artifact_viewport_rasters(cx);
        }
        self.0
    }
}

impl ArtifactFile {
    pub fn render(self, kind: ArtifactViewerKind) -> AnyElement {
        let viewer = match kind {
            ArtifactViewerKind::Mermaid | ArtifactViewerKind::Svg => {
                let is_svg = kind == ArtifactViewerKind::Svg;
                let (text, title) = (&self.text, &self.title);
                return render_diagram_canvas(
                    self.id,
                    text,
                    is_svg,
                    title,
                    self.state,
                    &self.palette,
                );
            }
            ArtifactViewerKind::Csv => ViewElement::new(CsvViewer(self)).into_any_element(),
            ArtifactViewerKind::Image => ViewElement::new(ImageViewer(self)).into_any_element(),
            ArtifactViewerKind::Audio => render_media_card(&self, true),
            ArtifactViewerKind::Video => render_media_card(&self, false),
            ArtifactViewerKind::Code | ArtifactViewerKind::Markdown | ArtifactViewerKind::Html => {
                ViewElement::new(CodeViewer(self)).into_any_element()
            }
        };
        ViewElement::new(ReleaseViewportRastersOnRender(viewer)).into_any_element()
    }

    fn badge(&self, text: impl Into<SharedString>) -> Div {
        let p = self.palette;
        words(10.5, p.accent_text, text.into())
            .px(px(6.0))
            .py(px(1.0))
            .rounded(px(4.0))
            .bg(p.row_selected)
            .font_weight(FontWeight::SEMIBOLD)
    }

    fn header(&self, badge: impl Into<SharedString>, facts: String, tools: Div) -> Div {
        let p = self.palette;
        h_flex()
            .w_full()
            .flex_wrap()
            .justify_between()
            .gap(px(6.0))
            .px(px(10.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(p.hairline)
            .child(
                h_flex()
                    .gap(px(6.0))
                    .flex_shrink_0()
                    .child(self.badge(badge))
                    .child(words(11.0, p.text_muted, facts)),
            )
            .child(tools.flex_shrink_0())
    }

    fn copy_button(
        &self,
        name: &str,
        label: &'static str,
        copied: SharedString,
        message: &'static str,
    ) -> Button {
        let state = self.state.clone();
        ghost_icon_button(format!("{}-{name}-copy", self.id), IconName::Copy, label)
            .on_click(move |_, _, cx| copy_and_toast(&state, copied.clone(), message, cx))
    }

    fn export_button(
        &self,
        name: &str,
        extension: &str,
        label: &'static str,
        bytes: impl Fn() -> Vec<u8> + 'static,
    ) -> Button {
        let state = self.state.clone();
        let file_name = format!("{}.{extension}", sanitize_filename_stem(&self.title));
        Button::new(SharedString::from(format!("{}-{name}-exp", self.id)))
            .xsmall()
            .ghost()
            .label("Export")
            .on_click(move |_, window, cx| {
                export_raw_bytes(bytes(), &file_name, label, state.clone(), window, cx);
            })
    }

    fn card(&self) -> Div {
        v_flex()
            .w_full()
            .rounded(px(10.0))
            .bg(self.palette.card)
            .border_1()
            .border_color(self.palette.hairline)
    }
}
