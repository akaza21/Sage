use sage_domain::{
    editor::{DiffLine, FileDiff},
    file_operations::GitFileMutationAction,
    repository::ProjectRepositoryStatus,
    resource::ResourceRef,
};
use serde::{Deserialize, Serialize};

use crate::id::RemotePath;
use crate::rpc_project::PullRequestAction;
use crate::rpc_repository::RepositoryOp;

fn default_origin() -> String {
    "origin".to_owned()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum WireGitDiffScope {
    Staged,
    Unstaged,
    Commit { oid: String },
    SinceBase { base: String, head: String },
    File { path: RemotePath },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum GitOpRequest {
    Status {
        project_id: String,
        #[serde(default)]
        refresh: bool,
    },
    WatchProject {
        project_id: Option<String>,
        #[serde(default = "default_true")]
        refresh_on_file_changes: bool,
    },
    RefreshIfChanged {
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
    DiscardShown {
        project_id: String,
        shown: FileDiff,
        scope: Option<WireGitDiffScope>,
    },
    ChangeAll {
        project_id: String,
        root_id: String,
        action: GitFileMutationAction,
    },
    StageAllToCommit {
        project_id: String,
        root_id: String,
    },
    Commit {
        project_id: String,
        root_id: String,
        message: Option<String>,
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
        #[serde(default)]
        from: Option<String>,
    },
    CheckoutBranch {
        project_id: String,
        root_id: String,
        branch: String,
    },
    Fetch {
        project_id: String,
        root_id: String,
        #[serde(default = "default_origin")]
        remote: String,
    },
    Pull {
        project_id: String,
        root_id: String,
    },
    Push {
        project_id: String,
        root_id: String,
        #[serde(default = "default_origin")]
        remote: String,
    },
    Sync {
        project_id: String,
        root_id: String,
        #[serde(default = "default_origin")]
        remote: String,
    },
    Worktrees {
        project_id: String,
        root_id: String,
    },
    Clone {
        url: String,
        parent_dir: RemotePath,
        #[serde(default)]
        clone_id: Option<String>,
    },
    CancelClone {
        clone_id: String,
    },
    FileHistory {
        project_id: String,
        resource: ResourceRef,
        count: usize,
    },
    ChangeBlock {
        project_id: String,
        resource: ResourceRef,
        lines: Vec<DiffLine>,
        action: WireBlockAction,
    },
    ResolveConflict {
        project_id: String,
        resource: ResourceRef,
        action: GitFileMutationAction,
        confirmed: bool,
    },
    PullRequests {
        actions: Vec<PullRequestAction>,
    },
    Repository {
        project_id: String,
        root_id: String,
        action: RepositoryOp,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WireBlockAction {
    Stage,
    Unstage,
    Undo,
}

impl GitOpRequest {
    pub const fn method_name(&self) -> &'static str {
        match self {
            Self::Status { .. } => "gitOp.status",
            Self::WatchProject { .. } => "gitOp.watchProject",
            Self::RefreshIfChanged { .. } => "gitOp.refreshIfChanged",
            Self::Diff { .. } => "gitOp.diff",
            Self::Stage { .. } => "gitOp.stage",
            Self::Unstage { .. } => "gitOp.unstage",
            Self::Discard { .. } => "gitOp.discard",
            Self::DiscardShown { .. } => "gitOp.discardShown",
            Self::ChangeAll { .. } => "gitOp.changeAll",
            Self::StageAllToCommit { .. } => "gitOp.stageAllToCommit",
            Self::Commit { .. } => "gitOp.commit",
            Self::Branches { .. } => "gitOp.branches",
            Self::CreateBranch { .. } => "gitOp.createBranch",
            Self::CheckoutBranch { .. } => "gitOp.checkoutBranch",
            Self::Fetch { .. } => "gitOp.fetch",
            Self::Pull { .. } => "gitOp.pull",
            Self::Push { .. } => "gitOp.push",
            Self::Sync { .. } => "gitOp.sync",
            Self::Worktrees { .. } => "gitOp.worktrees",
            Self::Clone { .. } => "gitOp.clone",
            Self::CancelClone { .. } => "gitOp.cancelClone",
            Self::FileHistory { .. } => "gitOp.fileHistory",
            Self::ChangeBlock { .. } => "gitOp.changeBlock",
            Self::ResolveConflict { .. } => "gitOp.resolveConflict",
            Self::PullRequests { .. } => "gitOp.pullRequests",
            Self::Repository { .. } => "gitOp.repository",
        }
    }
}

impl PartialEq for GitOpRequest {
    fn eq(&self, other: &Self) -> bool {
        serde_json::to_value(self).ok() == serde_json::to_value(other).ok()
    }
}

impl Eq for GitOpRequest {}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum GitOpResponse {
    Status(ProjectRepositoryStatus),
    Diff(FileDiff),
    Count {
        count: usize,
    },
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
    Value {
        json: serde_json::Value,
    },
    Bytes {
        #[serde(with = "crate::b64_bytes")]
        bytes: Vec<u8>,
    },
}

impl PartialEq for GitOpResponse {
    fn eq(&self, other: &Self) -> bool {
        serde_json::to_value(self).ok() == serde_json::to_value(other).ok()
    }
}

impl Eq for GitOpResponse {}

/// Maximum ordered input payload bytes admitted in a single `TerminalOpRequest::WriteBatch` (`#1417`).
pub const MAX_REMOTE_WRITE_BATCH_BYTES: usize = 65_536;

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
    /// Negotiated base64-encoded ordered write batch up to `MAX_REMOTE_WRITE_BATCH_BYTES` (`#1417`).
    WriteBatch {
        handle: u64,
        seq: u64,
        #[serde(with = "crate::b64_bytes")]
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

impl TerminalOpRequest {
    pub const fn method_name(&self) -> &'static str {
        match self {
            Self::Open { .. } => "terminalOp.open",
            Self::Write { .. } => "terminalOp.write",
            Self::WriteBatch { .. } => "terminalOp.writeBatch",
            Self::Resize { .. } => "terminalOp.resize",
            Self::Attach { .. } => "terminalOp.attach",
            Self::Close { .. } => "terminalOp.close",
        }
    }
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
