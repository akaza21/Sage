//! Thin delegating facade for repository state, Git CLI operations, worktrees, and clones.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use sage_core::error::AppResult;
use sage_domain::editor::{DiffLine, FileDiff};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;
use sage_git::BranchDetail;
use sage_git::blocks::BlockAction;
use sage_git::commit_graph::{GraphCursor, GraphPage};
use sage_git::diff::GitDiffScope;
use sage_git::file_history::FileCommit;
use sage_git::stash::{StashApplied, StashList};
use sage_git::worktrees::{RemovedWorktree, Worktree};
use sage_workbench_store::CleanupOutcome;

use super::{BackendRuntime, WorktreeUsers};

#[derive(Clone)]
pub struct ProjectWorktree {
    pub worktree: Worktree,
    pub opens: Option<String>,
    pub used_by: Vec<String>,
}

impl ProjectWorktree {
    fn from_engine(w: sage_host_runtime::ProjectWorktree) -> Self {
        Self {
            worktree: w.worktree,
            opens: w.opens,
            used_by: w.used_by,
        }
    }

    fn to_engine(&self) -> sage_host_runtime::ProjectWorktree {
        sage_host_runtime::ProjectWorktree {
            worktree: self.worktree.clone(),
            opens: self.opens.clone(),
            used_by: self.used_by.clone(),
        }
    }
}

impl BackendRuntime {
    pub fn git_file_diff(&self, project_id: &str, resource: &ResourceRef) -> AppResult<FileDiff> {
        self.inner.engine.git_file_diff(project_id, resource)
    }

    pub fn git_scoped_file_diff(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        scope: Option<GitDiffScope>,
    ) -> AppResult<FileDiff> {
        self.inner
            .engine
            .git_scoped_file_diff(project_id, resource, scope)
    }

    pub fn file_commits(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        count: usize,
    ) -> AppResult<Vec<FileCommit>> {
        self.inner.engine.file_commits(project_id, resource, count)
    }

    pub fn graph_refs(&self, project_id: &str, root_id: &str) -> AppResult<Vec<u8>> {
        self.inner.engine.graph_refs(project_id, root_id)
    }

    pub fn commit_graph(
        &self,
        project_id: &str,
        root_id: &str,
        from: Option<GraphCursor>,
    ) -> AppResult<GraphPage> {
        self.inner.engine.commit_graph(project_id, root_id, from)
    }

    pub fn commit_files(
        &self,
        project_id: &str,
        root_id: &str,
        oid: &str,
    ) -> AppResult<(Vec<FileChange>, bool)> {
        self.inner.engine.commit_files(project_id, root_id, oid)
    }

    pub fn files_since_base(
        &self,
        project_id: &str,
        root_id: &str,
        base: &str,
        head: &str,
    ) -> AppResult<(Vec<FileChange>, bool)> {
        self.inner
            .engine
            .files_since_base(project_id, root_id, base, head)
    }

    pub fn git_whole_file_diff(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        scope: Option<GitDiffScope>,
    ) -> AppResult<FileDiff> {
        self.inner
            .engine
            .git_whole_file_diff(project_id, resource, scope)
    }

    pub fn git_change_block(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        lines: Vec<DiffLine>,
        action: BlockAction,
    ) -> AppResult<()> {
        self.inner
            .engine
            .git_change_block(project_id, resource, lines, action)
    }

    pub fn git_discard_shown_file(
        &self,
        project_id: &str,
        shown: &FileDiff,
        scope: Option<GitDiffScope>,
    ) -> AppResult<()> {
        self.inner
            .engine
            .git_discard_shown_file(project_id, shown, scope)
    }

    pub fn git_change_all(
        &self,
        project_id: &str,
        root_id: &str,
        action: GitFileMutationAction,
    ) -> AppResult<usize> {
        self.inner
            .engine
            .git_change_all(project_id, root_id, action)
    }

    pub fn git_stage_all_to_commit(&self, project_id: &str, root_id: &str) -> AppResult<usize> {
        self.inner
            .engine
            .git_stage_all_to_commit(project_id, root_id)
    }

    pub fn git_change_files(
        &self,
        project_id: &str,
        root_id: &str,
        resources: &[ResourceRef],
        action: GitFileMutationAction,
    ) -> AppResult<usize> {
        self.inner
            .engine
            .git_change_files(project_id, root_id, resources, action)
    }

    pub fn git_mutate_file(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        action: GitFileMutationAction,
    ) -> AppResult<()> {
        self.inner
            .engine
            .git_mutate_file(project_id, resource, action)
    }

    pub fn git_stage(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        self.inner.engine.git_stage(project_id, resource)
    }

    pub fn git_unstage(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        self.inner.engine.git_unstage(project_id, resource)
    }

    pub fn git_commit(&self, project_id: &str, root_id: &str, message: &str) -> AppResult<()> {
        self.inner.engine.git_commit(project_id, root_id, message)
    }

    pub fn git_amend(
        &self,
        project_id: &str,
        root_id: &str,
        expected_head_oid: &str,
        message: Option<&str>,
    ) -> AppResult<()> {
        self.inner
            .engine
            .git_amend(project_id, root_id, expected_head_oid, message)
    }

    pub fn git_undo_last_commit(
        &self,
        project_id: &str,
        root_id: &str,
        expected_head_oid: &str,
    ) -> AppResult<String> {
        self.inner
            .engine
            .git_undo_last_commit(project_id, root_id, expected_head_oid)
    }

    pub fn git_branches(
        &self,
        project_id: &str,
        root_id: &str,
    ) -> AppResult<sage_git::LocalBranchList> {
        self.inner.engine.git_branches(project_id, root_id)
    }

    pub fn git_merge_message(&self, project_id: &str, root_id: &str) -> AppResult<String> {
        self.inner.engine.git_merge_message(project_id, root_id)
    }

    pub fn git_stashes(&self, project_id: &str, root_id: &str) -> AppResult<StashList> {
        self.inner.engine.git_stashes(project_id, root_id)
    }

    pub fn git_save_stash(
        &self,
        project_id: &str,
        root_id: &str,
        message: Option<&str>,
    ) -> AppResult<()> {
        self.inner
            .engine
            .git_save_stash(project_id, root_id, message)
    }

    pub fn git_restore_stash(
        &self,
        project_id: &str,
        root_id: &str,
        oid: &str,
        drop_after: bool,
    ) -> AppResult<StashApplied> {
        self.inner
            .engine
            .git_restore_stash(project_id, root_id, oid, drop_after)
    }

    pub fn git_drop_stash(&self, project_id: &str, root_id: &str, oid: &str) -> AppResult<()> {
        self.inner.engine.git_drop_stash(project_id, root_id, oid)
    }

    pub fn git_checkout_branch(
        &self,
        project_id: &str,
        root_id: &str,
        branch: &str,
    ) -> AppResult<()> {
        self.inner
            .engine
            .git_checkout_branch(project_id, root_id, branch)
    }

    pub fn git_branch_details(
        &self,
        project_id: &str,
        root_id: &str,
    ) -> AppResult<Vec<BranchDetail>> {
        self.inner.engine.git_branch_details(project_id, root_id)
    }

    pub fn git_delete_merged_branch(
        &self,
        project_id: &str,
        root_id: &str,
        branch: &str,
    ) -> AppResult<()> {
        self.inner
            .engine
            .git_delete_merged_branch(project_id, root_id, branch)
    }

    pub fn git_create_branch(
        &self,
        project_id: &str,
        root_id: &str,
        name: &str,
        from: Option<&str>,
    ) -> AppResult<()> {
        self.inner
            .engine
            .git_create_branch(project_id, root_id, name, from)
    }

    pub fn git_pull(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        self.inner.engine.git_pull(project_id, root_id)
    }

    pub fn git_fetch_remote(&self, project_id: &str, root_id: &str, remote: &str) -> AppResult<()> {
        self.inner
            .engine
            .git_fetch_remote(project_id, root_id, remote)
    }

    pub fn git_push_remote(&self, project_id: &str, root_id: &str, remote: &str) -> AppResult<()> {
        self.inner
            .engine
            .git_push_remote(project_id, root_id, remote)
    }

    pub fn git_sync_remote(&self, project_id: &str, root_id: &str, remote: &str) -> AppResult<()> {
        self.inner
            .engine
            .git_sync_remote(project_id, root_id, remote)
    }

    pub fn git_continue_rebase(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        self.inner.engine.git_continue_rebase(project_id, root_id)
    }

    pub fn git_continue_cherry_pick(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        self.inner
            .engine
            .git_continue_cherry_pick(project_id, root_id)
    }

    pub fn git_continue_revert(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        self.inner.engine.git_continue_revert(project_id, root_id)
    }

    pub fn git_abort_sequence(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        self.inner.engine.git_abort_sequence(project_id, root_id)
    }

    pub fn clone_repository(
        &self,
        address: &str,
        parent: &Path,
        cancelled: Arc<AtomicBool>,
        progress: impl Fn(&str) + Send + Sync + 'static,
    ) -> AppResult<PathBuf> {
        self.inner
            .engine
            .clone_repository(address, parent, cancelled, progress)
    }

    pub fn git_worktrees(
        &self,
        project_id: &str,
        root_id: &str,
        known_projects: &[String],
    ) -> AppResult<Vec<ProjectWorktree>> {
        Ok(self
            .inner
            .engine
            .git_worktrees(project_id, root_id, known_projects)?
            .into_iter()
            .map(ProjectWorktree::from_engine)
            .collect())
    }

    pub fn running_git_writers(&self) -> usize {
        self.inner.engine.running_git_writers()
    }

    pub fn git_add_worktree(
        &self,
        project_id: &str,
        root_id: &str,
        branch: &str,
        folder: &str,
    ) -> AppResult<()> {
        self.inner
            .engine
            .git_add_worktree(project_id, root_id, branch, folder)
    }

    pub fn git_remove_worktree(
        &self,
        project_id: &str,
        root_id: &str,
        shown: &ProjectWorktree,
        users: &WorktreeUsers,
    ) -> AppResult<RemovedWorktree> {
        self.inner
            .engine
            .git_remove_worktree(project_id, root_id, &shown.to_engine(), users)
    }

    pub fn unsaved_work_in_worktree(&self, shown: &ProjectWorktree) -> Option<String> {
        self.inner
            .engine
            .unsaved_work_in_worktree(&shown.to_engine())
    }

    pub fn remove_empty_folder(&self, folder: &Path) -> RemovedWorktree {
        self.inner.engine.remove_empty_folder(folder)
    }

    pub fn remove_project(&self, project_id: &str) -> AppResult<CleanupOutcome> {
        self.inner.engine.remove_project(project_id)
    }

    pub fn refuse_worktree_in_use(
        &self,
        shown: &ProjectWorktree,
        users: &WorktreeUsers,
    ) -> AppResult<()> {
        self.inner
            .engine
            .refuse_worktree_in_use(&shown.to_engine(), users)
    }
}
