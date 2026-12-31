use serde::{Deserialize, Serialize};

pub use crate::artifacts_media::{
    ALLOWED_ANNOTATION_ANCHOR_KINDS, ARTIFACT_MEDIA_MANIFEST_VERSION, ArtifactMediaManifest,
    ArtifactMediaSource, MAX_ANNOTATION_ANCHOR_JSON_BYTES, MAX_ARTIFACT_BLOB_BYTES,
    MAX_ARTIFACT_BLOB_CHUNK_BYTES, MAX_ARTIFACT_IMAGE_EDGE_PX, MAX_WORKSPACE_PREVIEW_BYTES,
    MAX_WORKSPACE_TEXT_PREVIEW_BYTES, SpatialAnchor, is_allowed_media_blob_ext,
    is_valid_sha256_hex, mime_for_media_ext,
};
use crate::error::{AppError, AppResult};

pub const MAX_ARTIFACT_ID_BYTES: usize = 64;
pub const MAX_SEGMENT_BYTES: usize = 128;
pub const MAX_TITLE_BYTES: usize = 160;
pub const MAX_SUMMARY_BYTES: usize = 400;
pub const MAX_LANGUAGE_BYTES: usize = 32;
pub const MAX_CONTENT_BYTES: usize = 512 * 1024;
pub const MAX_ARTIFACTS_PER_CHAT: usize = 128;
pub const MAX_VERSIONS_PER_ARTIFACT: i64 = 200;
pub const MAX_ANNOTATIONS_PER_ARTIFACT: usize = 64;
pub const MAX_ANNOTATION_QUOTE_BYTES: usize = 1024;
pub const MAX_ANNOTATION_ANCHOR_BYTES: usize = 256;
pub const MAX_ANNOTATION_COMMENT_BYTES: usize = 2048;

fn default_anchor_kind() -> String {
    "text".to_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArtifactKind {
    Markdown,
    #[serde(alias = "diagram")]
    Mermaid,
    Svg,
    Html,
    Csv,
    Code,
    Image,
    Audio,
    Video,
    Widget,
}

impl ArtifactKind {
    pub const ALL_NAMES: [&'static str; 10] = [
        "markdown", "mermaid", "svg", "html", "csv", "code", "image", "audio", "video", "widget",
    ];

    pub fn parse(value: &str) -> AppResult<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "markdown" => Ok(Self::Markdown),
            "mermaid" | "diagram" => Ok(Self::Mermaid),
            "svg" => Ok(Self::Svg),
            "html" => Ok(Self::Html),
            "csv" => Ok(Self::Csv),
            "code" => Ok(Self::Code),
            "image" => Ok(Self::Image),
            "audio" => Ok(Self::Audio),
            "video" => Ok(Self::Video),
            "widget" => Ok(Self::Widget),
            _ => Err(AppError::InvalidRequest(
                "artifact kind must be one of markdown, mermaid, svg, html, csv, code, image, audio, video, or widget".into(),
            )),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Mermaid => "mermaid",
            Self::Svg => "svg",
            Self::Html => "html",
            Self::Csv => "csv",
            Self::Code => "code",
            Self::Image => "image",
            Self::Audio => "audio",
            Self::Video => "video",
            Self::Widget => "widget",
        }
    }

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Mermaid => "mmd",
            Self::Svg => "svg",
            Self::Html => "html",
            Self::Csv => "csv",
            Self::Code => "txt",
            Self::Image => "img",
            Self::Audio => "audio",
            Self::Video => "video",
            Self::Widget => "json",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateArtifactInput {
    pub project_id: String,
    pub chat_id: String,
    pub turn_id: Option<String>,
    pub id: String,
    pub title: String,
    pub kind: ArtifactKind,
    pub language: Option<String>,
    pub content: String,
    pub summary: String,
    pub actionable: bool,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateArtifactInput {
    pub project_id: String,
    pub chat_id: String,
    pub turn_id: Option<String>,
    pub id: String,
    pub content: String,
    pub summary: Option<String>,
    pub title: Option<String>,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactVersionSummary {
    pub version: i64,
    pub title: String,
    pub summary: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactSummary {
    pub id: String,
    pub project_id: String,
    pub chat_id: String,
    pub turn_id: Option<String>,
    pub title: String,
    pub kind: ArtifactKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub summary: String,
    pub actionable: bool,
    pub version: i64,
    pub unresolved_annotation_count: usize,
    pub resolved_annotation_count: usize,
    pub created_at: i64,
    pub updated_at: i64,
    pub file_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactAnnotation {
    pub id: String,
    pub project_id: String,
    pub chat_id: String,
    pub artifact_id: String,
    pub version: i64,
    pub quote: String,
    pub anchor: String,
    #[serde(default = "default_anchor_kind")]
    pub anchor_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_json: Option<String>,
    pub comment: String,
    pub resolved: bool,
    pub created_at: i64,
    pub resolved_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactRecord {
    #[serde(flatten)]
    pub summary: ArtifactSummary,
    pub content: String,
    pub requested_version: i64,
    pub versions: Vec<ArtifactVersionSummary>,
    pub unresolved_annotations: Vec<ArtifactAnnotation>,
    pub annotations: Vec<ArtifactAnnotation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateAnnotationInput {
    pub id: String,
    pub project_id: String,
    pub chat_id: String,
    pub artifact_id: String,
    pub version: Option<i64>,
    pub quote: String,
    pub anchor: String,
    pub anchor_kind: Option<String>,
    pub anchor_json: Option<String>,
    pub comment: String,
    pub now_ms: i64,
}

/// Structured anchor persisted inside `artifact_annotations.anchor` for line-level code/diff
/// comments and diagram node annotations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StructuredArtifactAnchor {
    Line { line: usize, is_old: bool },
    Node { node_id: String },
}

pub fn format_line_anchor(line: usize, is_old: bool) -> String {
    let side = if is_old { "old" } else { "new" };
    format!(r#"{{"anchor_kind":"line","anchor_json":{{"line":{line},"side":"{side}"}}}}"#)
}

pub fn format_node_anchor(node_id: &str) -> String {
    let clean: String = node_id
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect();
    let encoded = serde_json::to_string(clean.trim()).unwrap_or_else(|_| "\"node\"".into());
    format!(r#"{{"anchor_kind":"node","anchor_json":{{"nodeId":{encoded}}}}}"#)
}

pub fn parse_structured_anchor(anchor: &str) -> Option<StructuredArtifactAnchor> {
    let trimmed = anchor.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    let val: serde_json::Value = serde_json::from_str(trimmed).ok()?;
    let kind = val.get("anchor_kind")?.as_str()?;
    let json = val.get("anchor_json")?;
    match kind {
        "line" => {
            let line = usize::try_from(json.get("line")?.as_u64()?).ok()?;
            let is_old = json.get("side").and_then(serde_json::Value::as_str) == Some("old");
            Some(StructuredArtifactAnchor::Line { line, is_old })
        }
        "node" => {
            let node_id = json.get("nodeId")?.as_str()?.trim();
            (!node_id.is_empty()).then(|| StructuredArtifactAnchor::Node {
                node_id: node_id.to_owned(),
            })
        }
        _ => None,
    }
}

pub fn format_anchor_badge(anchor: &str) -> String {
    match parse_structured_anchor(anchor) {
        Some(StructuredArtifactAnchor::Line { line, is_old: true }) => format!("-L{line}"),
        Some(StructuredArtifactAnchor::Line {
            line,
            is_old: false,
        }) => format!("L{line}"),
        Some(StructuredArtifactAnchor::Node { node_id }) => format!("Node: {node_id}"),
        None => anchor.trim().to_owned(),
    }
}
