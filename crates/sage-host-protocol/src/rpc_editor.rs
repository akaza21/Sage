use sage_domain::{
    editor::{
        DocumentVersion, EditorBufferVersion, EditorConflict, EditorDocument, EditorSaveResult,
        TextEncoding,
    },
    resource::ResourceRef,
};
use serde::{Deserialize, Serialize};

/// Maximum number of ordered range edits accepted in one `EditorSaveRanges` request (`#1400`).
pub const MAX_RANGE_EDITS: usize = 64;
/// Maximum combined inserted text payload across all edits in one `EditorSaveRanges` request (`#1400`).
pub const MAX_RANGE_EDIT_PAYLOAD_BYTES: usize = 256 * 1024;
/// Maximum raw chunk size for chunked remote editor transfers (`1.5 MiB` raw -> `~2.1 MiB` base64 JSON, `#1401`).
pub const MAX_EDITOR_TRANSFER_CHUNK_RAW_BYTES: u32 = 1_572_864;
/// Maximum concurrent chunks in flight per chunked editor transfer (`#1401`).
pub const MAX_IN_FLIGHT_EDITOR_TRANSFER_CHUNKS: usize = 2;

fn doc_version_eq(a: &DocumentVersion, b: &DocumentVersion) -> bool {
    a.fingerprint == b.fingerprint && a.byte_len == b.byte_len && a.modified_at == b.modified_at
}

fn conflict_eq(a: &Option<EditorConflict>, b: &Option<EditorConflict>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(lhs), Some(rhs)) => lhs.kind == rhs.kind && lhs.message == rhs.message,
        _ => false,
    }
}

/// Compact acknowledgement for untransformed editor saves without echoing document content (`#1399`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorSaveReceipt {
    pub outcome: String,
    pub resource: ResourceRef,
    pub disk: DocumentVersion,
    pub base: DocumentVersion,
    pub buffer_fingerprint: String,
    pub buffer_byte_len: u64,
    pub buffer_revision: u64,
    pub line_ending: String,
    pub encoding: TextEncoding,
}

impl PartialEq for EditorSaveReceipt {
    fn eq(&self, other: &Self) -> bool {
        self.outcome == other.outcome
            && self.resource == other.resource
            && doc_version_eq(&self.disk, &other.disk)
            && doc_version_eq(&self.base, &other.base)
            && self.buffer_fingerprint == other.buffer_fingerprint
            && self.buffer_byte_len == other.buffer_byte_len
            && self.buffer_revision == other.buffer_revision
            && self.line_ending == other.line_ending
            && self.encoding == other.encoding
    }
}

impl Eq for EditorSaveReceipt {}

impl EditorSaveReceipt {
    pub fn from_save_result(saved: &EditorSaveResult) -> Self {
        let doc = &saved.document;
        Self {
            outcome: saved.outcome.clone(),
            resource: doc.resource.clone(),
            disk: doc.disk.clone(),
            base: doc.base.clone(),
            buffer_fingerprint: doc.buffer.fingerprint.clone(),
            buffer_byte_len: doc.buffer.byte_len,
            buffer_revision: doc.buffer.revision,
            line_ending: doc.line_ending.clone(),
            encoding: doc.encoding,
        }
    }

    pub fn into_save_result(self, content: String) -> EditorSaveResult {
        EditorSaveResult {
            outcome: self.outcome,
            document: EditorDocument {
                resource: self.resource,
                disk: self.disk,
                base: self.base,
                buffer: EditorBufferVersion {
                    fingerprint: self.buffer_fingerprint,
                    byte_len: self.buffer_byte_len,
                    revision: self.buffer_revision,
                    content,
                },
                line_ending: self.line_ending,
                encoding: self.encoding,
                dirty: false,
                conflict: None,
            },
        }
    }
}

/// Ordered byte-offset replacement against canonical base document text (`#1400`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextRangeEdit {
    pub start: u64,
    pub end: u64,
    pub text: String,
}

/// Editor document metadata transferred ahead of chunked body bytes (`#1401`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorDocumentMeta {
    pub resource: ResourceRef,
    pub disk: DocumentVersion,
    pub base: DocumentVersion,
    pub buffer_fingerprint: String,
    pub buffer_byte_len: u64,
    pub buffer_revision: u64,
    pub line_ending: String,
    pub encoding: TextEncoding,
    pub dirty: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict: Option<EditorConflict>,
    pub content_byte_len: u64,
    pub content_sha256: String,
}

impl PartialEq for EditorDocumentMeta {
    fn eq(&self, other: &Self) -> bool {
        self.resource == other.resource
            && doc_version_eq(&self.disk, &other.disk)
            && doc_version_eq(&self.base, &other.base)
            && self.buffer_fingerprint == other.buffer_fingerprint
            && self.buffer_byte_len == other.buffer_byte_len
            && self.buffer_revision == other.buffer_revision
            && self.line_ending == other.line_ending
            && self.encoding == other.encoding
            && self.dirty == other.dirty
            && conflict_eq(&self.conflict, &other.conflict)
            && self.content_byte_len == other.content_byte_len
            && self.content_sha256 == other.content_sha256
    }
}

impl Eq for EditorDocumentMeta {}

impl EditorDocumentMeta {
    pub fn from_document(doc: &EditorDocument, content_sha256: String) -> Self {
        Self {
            resource: doc.resource.clone(),
            disk: doc.disk.clone(),
            base: doc.base.clone(),
            buffer_fingerprint: doc.buffer.fingerprint.clone(),
            buffer_byte_len: doc.buffer.byte_len,
            buffer_revision: doc.buffer.revision,
            line_ending: doc.line_ending.clone(),
            encoding: doc.encoding,
            dirty: doc.dirty,
            conflict: doc.conflict.clone(),
            content_byte_len: doc.buffer.content.len() as u64,
            content_sha256,
        }
    }

    pub fn into_document(self, content: String) -> EditorDocument {
        EditorDocument {
            resource: self.resource,
            disk: self.disk,
            base: self.base,
            buffer: EditorBufferVersion {
                fingerprint: self.buffer_fingerprint,
                byte_len: self.buffer_byte_len,
                revision: self.buffer_revision,
                content,
            },
            line_ending: self.line_ending,
            encoding: self.encoding,
            dirty: self.dirty,
            conflict: self.conflict,
        }
    }
}

/// Target save semantics for a chunked remote editor upload (`#1401`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EditorSaveTransferMode {
    Save,
    SaveAs,
    Rebase,
}
