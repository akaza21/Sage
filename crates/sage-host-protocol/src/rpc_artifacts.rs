use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum ArtifactOpRequest {
    List {
        project_id: String,
        chat_id: String,
    },
    /// Zero-body `artifact_id -> content_sha256` digest map for diagram deduplication and HTML thumbs (`#1386`).
    ListDigests {
        project_id: String,
        chat_id: String,
    },
    Search {
        query: String,
        limit: usize,
    },
    /// Bounded chat-scoped artifact search returning matching artifact IDs (`#1386`).
    SearchChat {
        project_id: String,
        chat_id: String,
        query: String,
        limit: usize,
    },
    Read {
        project_id: String,
        chat_id: String,
        artifact_id: String,
        version: Option<i64>,
    },
    Upsert {
        project_id: String,
        chat_id: String,
        turn_id: Option<String>,
        id: String,
        title: String,
        kind: String,
        language: Option<String>,
        content: String,
        summary: String,
        actionable: bool,
    },
    AddAnnotation {
        id: String,
        project_id: String,
        chat_id: String,
        artifact_id: String,
        version: Option<i64>,
        quote: String,
        anchor: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        anchor_kind: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        anchor_json: Option<String>,
        comment: String,
    },
    UpdateAnnotation {
        project_id: String,
        chat_id: String,
        artifact_id: String,
        annotation_id: String,
        comment: String,
    },
    ResolveAnnotation {
        project_id: String,
        chat_id: String,
        artifact_id: String,
        annotation_id: String,
        resolved: bool,
    },
    DeleteAnnotation {
        project_id: String,
        chat_id: String,
        artifact_id: String,
        annotation_id: String,
    },
    ReadBlob {
        sha256: String,
        ext: String,
        offset: u64,
        max_bytes: u32,
    },
}

impl ArtifactOpRequest {
    pub const fn method_name(&self) -> &'static str {
        match self {
            Self::List { .. } => "artifactOp.list",
            Self::ListDigests { .. } => "artifactOp.listDigests",
            Self::Search { .. } => "artifactOp.search",
            Self::SearchChat { .. } => "artifactOp.searchChat",
            Self::Read { .. } => "artifactOp.read",
            Self::Upsert { .. } => "artifactOp.upsert",
            Self::AddAnnotation { .. } => "artifactOp.addAnnotation",
            Self::UpdateAnnotation { .. } => "artifactOp.updateAnnotation",
            Self::ResolveAnnotation { .. } => "artifactOp.resolveAnnotation",
            Self::DeleteAnnotation { .. } => "artifactOp.deleteAnnotation",
            Self::ReadBlob { .. } => "artifactOp.readBlob",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum ArtifactOpResponse {
    List {
        items_json: Vec<serde_json::Value>,
    },
    /// Zero-body `artifact_id -> content_sha256` digests returned by `ArtifactOpRequest::ListDigests` (`#1386`).
    Digests {
        digests: BTreeMap<String, String>,
    },
    /// Matching artifact IDs returned by `ArtifactOpRequest::SearchChat` (`#1386`).
    Ids {
        ids: Vec<String>,
    },
    Read {
        record_json: serde_json::Value,
    },
    Upsert {
        record_json: serde_json::Value,
    },
    AddAnnotation {
        annotation_json: serde_json::Value,
    },
    Changed {
        changed: bool,
    },
    BlobChunk {
        #[serde(with = "crate::b64_bytes")]
        bytes: Vec<u8>,
        total_bytes: u64,
        mime: String,
        eof: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version_tag: Option<String>,
    },
}
