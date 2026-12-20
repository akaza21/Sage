use sage_core::artifacts::{
    ArtifactAnnotation, ArtifactKind, ArtifactRecord, ArtifactSummary, ArtifactVersionSummary,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArtifactKindDto {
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

impl From<ArtifactKind> for ArtifactKindDto {
    fn from(kind: ArtifactKind) -> Self {
        match kind {
            ArtifactKind::Markdown => Self::Markdown,
            ArtifactKind::Mermaid => Self::Mermaid,
            ArtifactKind::Svg => Self::Svg,
            ArtifactKind::Html => Self::Html,
            ArtifactKind::Csv => Self::Csv,
            ArtifactKind::Code => Self::Code,
            ArtifactKind::Image => Self::Image,
            ArtifactKind::Audio => Self::Audio,
            ArtifactKind::Video => Self::Video,
            ArtifactKind::Widget => Self::Widget,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactVersionSummaryDto {
    pub version: i64,
    pub title: String,
    pub summary: String,
    pub created_at: i64,
}

impl From<ArtifactVersionSummary> for ArtifactVersionSummaryDto {
    fn from(item: ArtifactVersionSummary) -> Self {
        Self {
            version: item.version,
            title: item.title,
            summary: item.summary,
            created_at: item.created_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactAnnotationDto {
    pub id: String,
    pub project_id: String,
    pub chat_id: String,
    pub artifact_id: String,
    pub version: i64,
    pub quote: String,
    pub anchor: String,
    pub comment: String,
    pub resolved: bool,
    pub created_at: i64,
    pub resolved_at: Option<i64>,
}

impl From<ArtifactAnnotation> for ArtifactAnnotationDto {
    fn from(item: ArtifactAnnotation) -> Self {
        Self {
            id: item.id,
            project_id: item.project_id,
            chat_id: item.chat_id,
            artifact_id: item.artifact_id,
            version: item.version,
            quote: item.quote,
            anchor: item.anchor,
            comment: item.comment,
            resolved: item.resolved,
            created_at: item.created_at,
            resolved_at: item.resolved_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactSummaryDto {
    pub id: String,
    pub project_id: String,
    pub chat_id: String,
    pub turn_id: Option<String>,
    pub title: String,
    pub kind: ArtifactKindDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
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

impl From<ArtifactSummary> for ArtifactSummaryDto {
    fn from(item: ArtifactSummary) -> Self {
        Self {
            id: item.id,
            project_id: item.project_id,
            chat_id: item.chat_id,
            turn_id: item.turn_id,
            title: item.title,
            kind: item.kind.into(),
            language: item.language,
            summary: item.summary,
            actionable: item.actionable,
            version: item.version,
            unresolved_annotation_count: item.unresolved_annotation_count,
            resolved_annotation_count: item.resolved_annotation_count,
            created_at: item.created_at,
            updated_at: item.updated_at,
            file_path: item.file_path,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactRecordDto {
    #[serde(flatten)]
    pub summary: ArtifactSummaryDto,
    pub content: String,
    pub requested_version: i64,
    pub versions: Vec<ArtifactVersionSummaryDto>,
    pub unresolved_annotations: Vec<ArtifactAnnotationDto>,
    pub annotations: Vec<ArtifactAnnotationDto>,
}

impl From<ArtifactRecord> for ArtifactRecordDto {
    fn from(record: ArtifactRecord) -> Self {
        Self {
            summary: record.summary.into(),
            content: record.content,
            requested_version: record.requested_version,
            versions: record.versions.into_iter().map(Into::into).collect(),
            unresolved_annotations: record
                .unresolved_annotations
                .into_iter()
                .map(Into::into)
                .collect(),
            annotations: record.annotations.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactUpdatedEventV1 {
    pub artifact: ArtifactSummaryDto,
    pub open: bool,
    pub is_new: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_block_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_section_offset: Option<usize>,
    #[serde(default)]
    pub streaming: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactStreamEventV1 {
    pub project_id: String,
    pub chat_id: String,
    pub artifact_id: String,
    pub tool_call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ArtifactKindDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_block_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_section_offset: Option<usize>,
    pub streaming: bool,
    pub open: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CreateArtifactToolArgs {
    #[serde(default, alias = "artifact_id")]
    pub id: Option<String>,
    pub title: String,
    pub kind: String,
    #[serde(default)]
    pub language: Option<String>,
    pub content: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub actionable: Option<bool>,
    #[serde(default)]
    pub open: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UpdateArtifactToolArgs {
    pub id: String,
    pub content: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub resolved_annotation_ids: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PatchArtifactToolArgs {
    pub id: String,
    #[serde(default)]
    pub find: Option<String>,
    #[serde(default)]
    pub replace: Option<String>,
    #[serde(default)]
    pub append: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub resolved_annotation_ids: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReadArtifactToolArgs {
    pub id: String,
    #[serde(default)]
    pub version: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ListArtifactsToolArgs {}
