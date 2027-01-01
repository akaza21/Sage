use std::ops::Range;

use sage_domain::{
    editor::{
        BufferRebaseRequest, BufferSnapshotRequest, DocumentVersion, EditorDocument,
        EditorSaveResult, TextEncoding, TextFile,
    },
    project::DirectoryListing,
    resource::ResourceRef,
};
use serde::{Deserialize, Serialize};

use crate::id::RemotePath;
pub use crate::rpc_artifacts::{ArtifactOpRequest, ArtifactOpResponse};
pub use crate::rpc_editor::{
    EditorDocumentMeta, EditorSaveReceipt, EditorSaveTransferMode,
    MAX_EDITOR_TRANSFER_CHUNK_RAW_BYTES, MAX_IN_FLIGHT_EDITOR_TRANSFER_CHUNKS,
    MAX_RANGE_EDIT_PAYLOAD_BYTES, MAX_RANGE_EDITS, TextRangeEdit,
};
pub use crate::rpc_git_term::{
    GitOpRequest, GitOpResponse, MAX_REMOTE_WRITE_BATCH_BYTES, TerminalOpRequest,
    TerminalOpResponse, WireBlockAction, WireGitDiffScope,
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
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        force_refresh: bool,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        known_version: Option<DocumentVersion>,
    },
    EditorSave {
        project_id: String,
        request: BufferSnapshotRequest,
        #[serde(default)]
        as_typed: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        compact_receipt: bool,
    },
    /// Bounded changed-range save against a verified remote base revision (`#1400`).
    EditorSaveRanges {
        project_id: String,
        resource: ResourceRef,
        base: DocumentVersion,
        line_ending: String,
        #[serde(default)]
        encoding: TextEncoding,
        revision: u64,
        #[serde(default)]
        as_typed: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        compact_receipt: bool,
        expected_text_fingerprint: String,
        expected_text_byte_len: u64,
        edits: Vec<TextRangeEdit>,
    },
    /// Begin opening an editor document that may exceed the single-frame encoded limit (`#1401`).
    EditorOpenTransferBegin {
        project_id: String,
        resource: ResourceRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        known_version: Option<DocumentVersion>,
    },
    EditorOpenTransferChunk {
        transfer_id: String,
        offset: u64,
        max_bytes: u32,
    },
    /// Begin uploading an editor save that exceeds the single-frame encoded limit (`#1401`).
    EditorSaveTransferBegin {
        project_id: String,
        resource: ResourceRef,
        base: DocumentVersion,
        line_ending: String,
        #[serde(default)]
        encoding: TextEncoding,
        revision: u64,
        #[serde(default)]
        as_typed: bool,
        mode: EditorSaveTransferMode,
        total_bytes: u64,
        sha256: String,
    },
    EditorSaveTransferChunk {
        transfer_id: String,
        offset: u64,
        #[serde(with = "crate::b64_bytes")]
        bytes: Vec<u8>,
    },
    EditorSaveTransferCommit {
        transfer_id: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        compact_receipt: bool,
    },
    EditorTransferCancel {
        transfer_id: String,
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

impl WorkspaceOpRequest {
    pub const fn method_name(&self) -> &'static str {
        match self {
            Self::Browse { .. } => "workspaceOp.browse",
            Self::Create { .. } => "workspaceOp.create",
            Self::Rename { .. } => "workspaceOp.rename",
            Self::Trash { .. } => "workspaceOp.trash",
            Self::ReadText { .. } => "workspaceOp.readText",
            Self::ReadImage { .. } => "workspaceOp.readImage",
            Self::ReadPreview { .. } => "workspaceOp.readPreview",
            Self::EditorOpen { .. } => "workspaceOp.editorOpen",
            Self::EditorSave { .. } => "workspaceOp.editorSave",
            Self::EditorSaveRanges { .. } => "workspaceOp.editorSaveRanges",
            Self::EditorOpenTransferBegin { .. } => "workspaceOp.editorOpenTransferBegin",
            Self::EditorOpenTransferChunk { .. } => "workspaceOp.editorOpenTransferChunk",
            Self::EditorSaveTransferBegin { .. } => "workspaceOp.editorSaveTransferBegin",
            Self::EditorSaveTransferChunk { .. } => "workspaceOp.editorSaveTransferChunk",
            Self::EditorSaveTransferCommit { .. } => "workspaceOp.editorSaveTransferCommit",
            Self::EditorTransferCancel { .. } => "workspaceOp.editorTransferCancel",
            Self::EditorSaveAs { .. } => "workspaceOp.editorSaveAs",
            Self::EditorFileOnDisk { .. } => "workspaceOp.editorFileOnDisk",
            Self::EditorRebase { .. } => "workspaceOp.editorRebase",
            Self::EditorDiscard { .. } => "workspaceOp.editorDiscard",
            Self::CheckFolderCanBeTrashed { .. } => "workspaceOp.checkFolderCanBeTrashed",
            Self::Search { .. } => "workspaceOp.search",
            Self::FindFiles { .. } => "workspaceOp.findFiles",
            Self::QuickOpenIndex { .. } => "workspaceOp.quickOpenIndex",
            Self::ClassifyWorkspacePaths { .. } => "workspaceOp.classifyWorkspacePaths",
            Self::ProjectRootPaths { .. } => "workspaceOp.projectRootPaths",
            Self::ListRemoteDirs { .. } => "workspaceOp.listRemoteDirs",
            Self::KeepUnsavedText { .. } => "workspaceOp.keepUnsavedText",
            Self::MoveFile { .. } => "workspaceOp.moveFile",
            Self::CopyFile { .. } => "workspaceOp.copyFile",
            Self::ReplaceInFile { .. } => "workspaceOp.replaceInFile",
            Self::UndoReplace { .. } => "workspaceOp.undoReplace",
        }
    }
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version_tag: Option<String>,
    },
    EditorDocument(EditorDocument),
    /// Conditional open confirmed the document matches the caller's known version (`#1402`).
    EditorUnchanged {
        disk: DocumentVersion,
        base: DocumentVersion,
        line_ending: String,
        encoding: TextEncoding,
    },
    /// Conditional open observed that the document was deleted on disk (`#1402`).
    EditorDeleted {
        disk: DocumentVersion,
    },
    DocumentVersion(DocumentVersion),
    EditorSave(EditorSaveResult),
    /// Compact save acknowledgement without echoing unchanged document text (`#1399`).
    EditorSaveReceipt(EditorSaveReceipt),
    EditorRebase(EditorSaveResult),
    EditorOpenTransferReady {
        transfer_id: String,
        meta: Box<EditorDocumentMeta>,
        total_bytes: u64,
        sha256: String,
        max_chunk_bytes: u32,
    },
    EditorTransferChunk {
        offset: u64,
        #[serde(with = "crate::b64_bytes")]
        bytes: Vec<u8>,
        eof: bool,
    },
    EditorSaveTransferAccepted {
        transfer_id: String,
        max_chunk_bytes: u32,
    },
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
