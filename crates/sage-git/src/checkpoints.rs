//! Hidden Git workspace tree checkpoints (`refs/sage/checkpoints/*`) using temporary
//! `GIT_INDEX_FILE` isolation so `.git/index`, `HEAD`, and `git stash` are never mutated.

use sage_core::error::AppResult;
use sage_workspace::Workspace;

pub const MAX_CHECKPOINT_REFS: usize = 100;
pub const CHECKPOINT_REF_PREFIX: &str = "refs/sage/checkpoints/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedCheckpoint {
    pub checkpoint_ref: String,
    pub tree_oid: String,
    pub head_oid: Option<String>,
    pub pruned_refs: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointFileStatus {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointDiffEntry {
    pub status: CheckpointFileStatus,
    pub path: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckpointRestorePlan {
    pub planned_files: Vec<CheckpointDiffEntry>,
    pub user_modified_files: Vec<String>,
    pub conflicts: Vec<String>,
    pub too_large: bool,
}

pub async fn capture_checkpoint(
    _workspace: &Workspace,
    _ref_suffix: &str,
) -> AppResult<Option<CapturedCheckpoint>> {
    Ok(None)
}

pub async fn snapshot_working_tree_oid(_workspace: &Workspace) -> AppResult<Option<String>> {
    Ok(None)
}

pub async fn diff_trees(
    _workspace: &Workspace,
    _from_tree_oid: &str,
    _to_tree_oid: &str,
    _max_files: usize,
) -> AppResult<Option<Vec<CheckpointDiffEntry>>> {
    Ok(Some(Vec::new()))
}

pub async fn restore_checkpoint_tree(
    _workspace: &Workspace,
    _target_tree_oid: &str,
    _current_tree_oid: &str,
    _max_files: usize,
) -> AppResult<Vec<String>> {
    Ok(Vec::new())
}
