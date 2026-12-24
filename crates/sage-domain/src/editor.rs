use serde::{Deserialize, Serialize};

use crate::resource::ResourceRef;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TextEncoding {
    #[default]
    Utf8,
    Utf8WithBom,
    Utf16Le,
    Windows1252,
}

impl TextEncoding {
    pub const ALL: [Self; 4] = [
        Self::Utf8,
        Self::Utf8WithBom,
        Self::Utf16Le,
        Self::Windows1252,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8WithBom => "UTF-8 with BOM",
            Self::Utf16Le => "UTF-16 LE",
            Self::Windows1252 => "Western (Windows 1252)",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextFile {
    pub resource: ResourceRef,
    pub content: String,
    pub byte_len: u64,
    pub line_ending: String,
    pub modified_at: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentVersion {
    pub fingerprint: String,
    pub byte_len: u64,
    pub modified_at: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorBufferVersion {
    pub fingerprint: String,
    pub byte_len: u64,
    pub revision: u64,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorConflict {
    pub kind: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorDocument {
    pub resource: ResourceRef,
    pub disk: DocumentVersion,
    pub base: DocumentVersion,
    pub buffer: EditorBufferVersion,
    pub line_ending: String,
    pub encoding: TextEncoding,
    pub dirty: bool,
    pub conflict: Option<EditorConflict>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BufferSnapshotRequest {
    pub resource: ResourceRef,
    pub base: DocumentVersion,
    pub line_ending: String,
    #[serde(default)]
    pub encoding: TextEncoding,
    pub content: String,
    pub revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BufferRebaseRequest {
    pub resource: ResourceRef,
    /// The disk version the user last saw; the absent version for a deleted File.
    pub expected_disk: DocumentVersion,
    pub line_ending: String,
    #[serde(default)]
    pub encoding: TextEncoding,
    pub content: String,
    pub revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BufferSnapshotAck {
    pub revision: u64,
    pub persisted_at: u64,
    pub dirty: bool,
    /// False when a newer revision was already stored.
    pub applied: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorSaveResult {
    pub outcome: String,
    pub document: EditorDocument,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveredEditorBuffer {
    pub resource: ResourceRef,
    pub revision: u64,
}

#[derive(Debug, Clone)]
pub struct PersistedEditorBuffer {
    pub resource: ResourceRef,
    pub base_fingerprint: String,
    pub base_byte_len: u64,
    pub base_modified_at: Option<u64>,
    pub line_ending: String,
    pub content: String,
    pub byte_len: u64,
    pub buffer_fingerprint: String,
    pub revision: u64,
    pub pending_temp_path: Option<String>,
}

pub struct ReplaceRecord<'a> {
    pub resource: &'a ResourceRef,
    pub temp_path: &'a str,
    pub fingerprint: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffLine {
    pub kind: String,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffHunk {
    pub header: String,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiff {
    pub resource: ResourceRef,
    pub hunks: Vec<DiffHunk>,
    pub binary: bool,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffWindow {
    pub diff: FileDiff,
    pub start_line: usize,
    pub total_lines: usize,
    pub next_line: Option<usize>,
}
