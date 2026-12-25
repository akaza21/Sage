use serde::{Deserialize, Serialize};

use crate::resource::ResourceRef;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryRef {
    pub root_id: String,
    pub relative_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChange {
    pub resource: ResourceRef,
    pub original_resource: Option<ResourceRef>,
    pub index_status: String,
    pub worktree_status: String,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    /// Optional content fingerprint (Git HEAD/index object hashes + worktree
    /// stat) so diff views can cache unchanged files without refetching.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob_hash: Option<String>,
    #[serde(default)]
    pub by_command: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitRecentCommit {
    pub sha: String,
    pub subject: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RootRepositoryStatus {
    pub root_id: String,
    pub state: String,
    pub branch: Option<String>,
    #[serde(default)]
    pub upstream: Option<String>,
    #[serde(default)]
    pub ahead: u64,
    #[serde(default)]
    pub behind: u64,
    #[serde(default)]
    pub branches: Vec<String>,
    #[serde(default)]
    pub branches_truncated: bool,
    #[serde(default)]
    pub recent_commits: Vec<GitRecentCommit>,
    #[serde(default)]
    pub recent_commits_truncated: bool,
    #[serde(default)]
    pub remotes: Vec<String>,
    #[serde(default)]
    pub remotes_truncated: bool,
    #[serde(default)]
    pub merge_in_progress: bool,
    #[serde(default)]
    pub rebase_in_progress: bool,
    #[serde(default)]
    pub cherry_pick_in_progress: bool,
    #[serde(default)]
    pub revert_in_progress: bool,
    pub changes: Vec<FileChange>,
    pub truncated: bool,
    /// More changes exist than `changes` lists; a truncated status without it
    /// may still be complete.
    #[serde(default)]
    pub changes_overflowed: bool,
    pub elapsed_ms: u64,
    pub message: Option<String>,
}

impl RootRepositoryStatus {
    pub fn unavailable(root_id: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            root_id: root_id.into(),
            state: "unavailable".into(),
            branch: None,
            upstream: None,
            ahead: 0,
            behind: 0,
            branches: Vec::new(),
            branches_truncated: false,
            recent_commits: Vec::new(),
            recent_commits_truncated: false,
            remotes: Vec::new(),
            remotes_truncated: false,
            merge_in_progress: false,
            rebase_in_progress: false,
            cherry_pick_in_progress: false,
            revert_in_progress: false,
            changes: Vec::new(),
            truncated: false,
            changes_overflowed: false,
            elapsed_ms: 0,
            message: Some(message.into()),
        }
    }

    pub fn not_repository(root_id: impl Into<String>, elapsed_ms: u64) -> Self {
        Self {
            root_id: root_id.into(),
            state: "notRepository".into(),
            branch: None,
            upstream: None,
            ahead: 0,
            behind: 0,
            branches: Vec::new(),
            branches_truncated: false,
            recent_commits: Vec::new(),
            recent_commits_truncated: false,
            remotes: Vec::new(),
            remotes_truncated: false,
            merge_in_progress: false,
            rebase_in_progress: false,
            cherry_pick_in_progress: false,
            revert_in_progress: false,
            changes: Vec::new(),
            truncated: false,
            changes_overflowed: false,
            elapsed_ms,
            message: None,
        }
    }

    pub fn repository_subdirectory(root_id: impl Into<String>, elapsed_ms: u64) -> Self {
        Self {
            root_id: root_id.into(),
            state: "notRepository".into(),
            branch: None,
            upstream: None,
            ahead: 0,
            behind: 0,
            branches: Vec::new(),
            branches_truncated: false,
            recent_commits: Vec::new(),
            recent_commits_truncated: false,
            remotes: Vec::new(),
            remotes_truncated: false,
            merge_in_progress: false,
            rebase_in_progress: false,
            cherry_pick_in_progress: false,
            revert_in_progress: false,
            changes: Vec::new(),
            truncated: false,
            changes_overflowed: false,
            elapsed_ms,
            message: Some(
                "This folder is inside a parent Git repository; select the repository top level for Source Control."
                    .into(),
            ),
        }
    }
}

/// One row of a folder-of-repositories list: branch and change count only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositorySummary {
    pub r#ref: RepositoryRef,
    /// `repository` or `unavailable`.
    pub state: String,
    pub branch: Option<String>,
    pub change_count: u64,
    /// More changes exist than `change_count` counts.
    pub changes_overflowed: bool,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRepositoryStatus {
    pub roots: Vec<RootRepositoryStatus>,
    pub truncated: bool,
    pub elapsed_ms: u64,
}
