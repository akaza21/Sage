use std::ops::Range;

use sage_domain::{
    editor::{
        BufferRebaseRequest, BufferSnapshotRequest, DocumentVersion, EditorDocument,
        EditorSaveResult, TextFile,
    },
    project::DirectoryListing,
    resource::ResourceRef,
};
use serde::{Deserialize, Serialize};

use crate::id::RemotePath;
pub use crate::rpc_git_term::{
    GitOpRequest, GitOpResponse, TerminalOpRequest, TerminalOpResponse, WireBlockAction,
    WireGitDiffScope,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireProjectRootPath {
    pub root_id: String,
    pub path: RemotePath,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDirEntry {
    pub name: String,
    pub path: RemotePath,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum ArtifactOpRequest {
    List {
        project_id: String,
        chat_id: String,
    },
    Search {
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum ArtifactOpResponse {
    List {
        items_json: Vec<serde_json::Value>,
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
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceEntryCreateKind {
    File,
    Directory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspacePathClass {
    File,
    Directory,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassifiedWorkspacePath {
    pub raw: String,
    pub class: WorkspacePathClass,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<ResourceRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum WorkspaceOpRequest {
    Browse {
        project_id: String,
        root_id: String,
        relative_path: String,
    },
    Create {
        project_id: String,
        resource: ResourceRef,
        kind: WorkspaceEntryCreateKind,
    },
    Rename {
        project_id: String,
        from: ResourceRef,
        to: ResourceRef,
    },
    Trash {
        project_id: String,
        resource: ResourceRef,
        is_directory: bool,
    },
    ReadText {
        project_id: String,
        resource: ResourceRef,
    },
    ReadImage {
        project_id: String,
        resource: ResourceRef,
    },
    ReadPreview {
        project_id: String,
        resource: ResourceRef,
        offset: u64,
        max_bytes: u32,
    },
    EditorOpen {
        project_id: String,
        resource: ResourceRef,
    },
    EditorSave {
        project_id: String,
        request: BufferSnapshotRequest,
        #[serde(default)]
        as_typed: bool,
    },
    EditorSaveAs {
        project_id: String,
        request: BufferRebaseRequest,
    },
    EditorFileOnDisk {
        project_id: String,
        resource: ResourceRef,
    },
    EditorRebase {
        project_id: String,
        request: BufferRebaseRequest,
    },
    EditorDiscard {
        project_id: String,
        resource: ResourceRef,
    },
    CheckFolderCanBeTrashed {
        project_id: String,
        resource: ResourceRef,
    },
    Search {
        project_id: String,
        query: String,
        options: serde_json::Value,
    },
    FindFiles {
        project_id: String,
        text: String,
        limit: usize,
        #[serde(default)]
        recent: Vec<ResourceRef>,
    },
    QuickOpenIndex {
        project_id: String,
    },
    ClassifyWorkspacePaths {
        project_id: String,
        paths: Vec<String>,
    },
    ProjectRootPaths {
        project_id: String,
    },
    ListRemoteDirs {
        path: Option<RemotePath>,
    },
    KeepUnsavedText {
        project_id: String,
        request: BufferSnapshotRequest,
    },
    MoveFile {
        project_id: String,
        from: ResourceRef,
        to_folder: ResourceRef,
    },
    CopyFile {
        project_id: String,
        from: ResourceRef,
        to_folder: ResourceRef,
    },
    ReplaceInFile {
        project_id: String,
        spec: serde_json::Value,
        resource: ResourceRef,
        matches: Vec<(u32, u32, bool)>,
        fingerprint: String,
        undo_room: usize,
    },
    UndoReplace {
        project_id: String,
        file: serde_json::Value,
    },
}

impl PartialEq for WorkspaceOpRequest {
    fn eq(&self, other: &Self) -> bool {
        serde_json::to_value(self).ok() == serde_json::to_value(other).ok()
    }
}

impl Eq for WorkspaceOpRequest {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSearchHitWire {
    pub resource: ResourceRef,
    pub line: u32,
    pub column: u32,
    pub line_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_match: Option<Range<usize>>,
    pub fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireRankedFile {
    pub root_id: String,
    pub relative_path: String,
    pub positions: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum WorkspaceOpResponse {
    Browse(DirectoryListing),
    Ack,
    Value {
        json: serde_json::Value,
    },
    ReadText(TextFile),
    ReadImage {
        #[serde(with = "crate::b64_bytes")]
        bytes: Vec<u8>,
    },
    PreviewChunk {
        #[serde(with = "crate::b64_bytes")]
        bytes: Vec<u8>,
        total_bytes: u64,
        mime: String,
        is_text: bool,
        eof: bool,
    },
    EditorDocument(EditorDocument),
    DocumentVersion(DocumentVersion),
    EditorSave(EditorSaveResult),
    EditorRebase(EditorSaveResult),
    Search {
        hits: Vec<WorkspaceSearchHitWire>,
        truncated: bool,
    },
    FoundFiles {
        results: Vec<WireRankedFile>,
        files: usize,
        truncated: bool,
    },
    QuickOpenIndex {
        entries: Vec<ResourceRef>,
        truncated: bool,
    },
    ClassifiedPaths {
        results: Vec<ClassifiedWorkspacePath>,
    },
    RootPaths {
        roots: Vec<WireProjectRootPath>,
    },
    RemoteDirs {
        current: RemotePath,
        parent: Option<RemotePath>,
        entries: Vec<RemoteDirEntry>,
    },
}

impl PartialEq for WorkspaceOpResponse {
    fn eq(&self, other: &Self) -> bool {
        serde_json::to_value(self).ok() == serde_json::to_value(other).ok()
    }
}

impl Eq for WorkspaceOpResponse {}
