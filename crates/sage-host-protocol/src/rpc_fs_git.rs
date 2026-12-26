use sage_domain::{
    editor::{
        BufferRebaseRequest, BufferSnapshotRequest, EditorDocument, EditorSaveResult, FileDiff,
        TextFile,
    },
    project::DirectoryListing,
    repository::ProjectRepositoryStatus,
    resource::ResourceRef,
};
use serde::{Deserialize, Serialize};

use crate::id::RemotePath;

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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum ArtifactOpResponse {
    List { items_json: Vec<serde_json::Value> },
    Read { record_json: serde_json::Value },
    Upsert { record_json: serde_json::Value },
    AddAnnotation { annotation_json: serde_json::Value },
    Changed { changed: bool },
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
    EditorOpen {
        project_id: String,
        resource: ResourceRef,
    },
    EditorSave {
        project_id: String,
        request: BufferSnapshotRequest,
    },
    EditorRebase {
        project_id: String,
        request: BufferRebaseRequest,
    },
    EditorDiscard {
        project_id: String,
        resource: ResourceRef,
    },
    Search {
        project_id: String,
        query: String,
        case_sensitive: bool,
        regex: bool,
        include_glob: Option<String>,
        exclude_glob: Option<String>,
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum WorkspaceOpResponse {
    Browse(DirectoryListing),
    Ack,
    ReadText(TextFile),
    ReadImage {
        #[serde(with = "crate::b64_bytes")]
        bytes: Vec<u8>,
    },
    EditorDocument(EditorDocument),
    EditorSave(EditorSaveResult),
    EditorRebase(EditorSaveResult),
    Search {
        hits: Vec<WorkspaceSearchHitWire>,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum WireGitDiffScope {
    Staged,
    Unstaged,
    Commit { oid: String },
    SinceBase { base: String, head: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum GitOpRequest {
    Status {
        project_id: String,
    },
    Diff {
        project_id: String,
        resource: ResourceRef,
        scope: Option<WireGitDiffScope>,
        whole_file: bool,
    },
    Stage {
        project_id: String,
        resources: Vec<ResourceRef>,
    },
    Unstage {
        project_id: String,
        resources: Vec<ResourceRef>,
    },
    Discard {
        project_id: String,
        resources: Vec<ResourceRef>,
    },
    Commit {
        project_id: String,
        root_id: String,
        message: String,
        amend_sha: Option<String>,
    },
    Branches {
        project_id: String,
        root_id: String,
    },
    CreateBranch {
        project_id: String,
        root_id: String,
        name: String,
        checkout: bool,
    },
    CheckoutBranch {
        project_id: String,
        root_id: String,
        branch: String,
    },
    Fetch {
        project_id: String,
        root_id: String,
    },
    Pull {
        project_id: String,
        root_id: String,
    },
    Push {
        project_id: String,
        root_id: String,
    },
    Worktrees {
        project_id: String,
        root_id: String,
    },
    Clone {
        url: String,
        parent_dir: RemotePath,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum GitOpResponse {
    Status(ProjectRepositoryStatus),
    Diff(FileDiff),
    Ack,
    Branches {
        branches: Vec<String>,
        current: Option<String>,
    },
    Worktrees {
        worktrees_json: Vec<serde_json::Value>,
    },
    Clone {
        cloned_path: RemotePath,
    },
}

impl PartialEq for GitOpResponse {
    fn eq(&self, other: &Self) -> bool {
        serde_json::to_value(self).ok() == serde_json::to_value(other).ok()
    }
}

impl Eq for GitOpResponse {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum TerminalOpRequest {
    Open {
        project_id: String,
        cwd: Option<RemotePath>,
        cols: u16,
        rows: u16,
        initial_command: Option<String>,
    },
    Write {
        handle: u64,
        data: Vec<u8>,
    },
    Resize {
        handle: u64,
        cols: u16,
        rows: u16,
    },
    Attach {
        handle: u64,
        #[serde(default)]
        last_stream_seq: u64,
    },
    Close {
        handle: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum TerminalOpResponse {
    Opened {
        handle: u64,
        cwd: Option<RemotePath>,
    },
    Attached {
        latest_stream_seq: u64,
        gap: bool,
    },
    Ack,
}
