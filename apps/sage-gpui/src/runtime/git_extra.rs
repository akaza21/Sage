//! Host-routed Git branch, remote, sequence, stash, and worktree operations.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use sage_core::error::AppResult;
use sage_git::BranchDetail;
use sage_git::stash::{StashApplied, StashList};
use sage_git::worktrees::RemovedWorktree;
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::GitOpRequest;
use sage_workbench_store::CleanupOutcome;

use super::git::ProjectWorktree;
use super::host_router_workspace::remote_unsupported;
use super::{BackendRuntime, WorktreeUsers};

impl BackendRuntime {
    pub fn git_branches(
        &self,
        project_id: &str,
        root_id: &str,
    ) -> AppResult<sage_git::LocalBranchList> {
        match self.host_for_project(project_id) {
            HostId::Local => self.inner.engine.git_branches(project_id, root_id),
            host => Ok(self.remote_git_branches(host, project_id, root_id)?.0),
        }
    }

    pub fn git_merge_message(&self, project_id: &str, root_id: &str) -> AppResult<String> {
        if self.host_for_project(project_id).is_remote() {
            return Ok(String::new());
        }
        self.inner.engine.git_merge_message(project_id, root_id)
    }

    pub fn git_stashes(&self, project_id: &str, root_id: &str) -> AppResult<StashList> {
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Git stashes"));
        }
        self.inner.engine.git_stashes(project_id, root_id)
    }

    pub fn git_save_stash(
        &self,
        project_id: &str,
        root_id: &str,
        message: Option<&str>,
    ) -> AppResult<()> {
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Git stashes"));
        }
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
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Git stashes"));
        }
        self.inner
            .engine
            .git_restore_stash(project_id, root_id, oid, drop_after)
    }

    pub fn git_drop_stash(&self, project_id: &str, root_id: &str, oid: &str) -> AppResult<()> {
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Git stashes"));
        }
        self.inner.engine.git_drop_stash(project_id, root_id, oid)
    }

    pub fn git_checkout_branch(
        &self,
        project_id: &str,
        root_id: &str,
        branch: &str,
    ) -> AppResult<()> {
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .git_checkout_branch(project_id, root_id, branch),
            host => self.remote_git_checkout_branch(host, project_id, root_id, branch),
        }
    }

    pub fn git_branch_details(
        &self,
        project_id: &str,
        root_id: &str,
    ) -> AppResult<Vec<BranchDetail>> {
        match self.host_for_project(project_id) {
            HostId::Local => self.inner.engine.git_branch_details(project_id, root_id),
            host => self.remote_git_branch_details(host, project_id, root_id),
        }
    }

    pub fn git_delete_merged_branch(
        &self,
        project_id: &str,
        root_id: &str,
        branch: &str,
    ) -> AppResult<()> {
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Deleting branches"));
        }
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
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .git_create_branch(project_id, root_id, name, from),
            host => self.remote_git_create_branch(host, project_id, root_id, name),
        }
    }

    pub fn git_pull(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        match self.host_for_project(project_id) {
            HostId::Local => self.inner.engine.git_pull(project_id, root_id),
            host => self.remote_git_simple(
                host,
                project_id,
                GitOpRequest::Pull {
                    project_id: project_id.to_owned(),
                    root_id: root_id.to_owned(),
                },
            ),
        }
    }

    pub fn git_fetch_remote(&self, project_id: &str, root_id: &str, remote: &str) -> AppResult<()> {
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .git_fetch_remote(project_id, root_id, remote),
            host => self.remote_git_simple(
                host,
                project_id,
                GitOpRequest::Fetch {
                    project_id: project_id.to_owned(),
                    root_id: root_id.to_owned(),
                },
            ),
        }
    }

    pub fn git_push_remote(&self, project_id: &str, root_id: &str, remote: &str) -> AppResult<()> {
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .git_push_remote(project_id, root_id, remote),
            host => self.remote_git_simple(
                host,
                project_id,
                GitOpRequest::Push {
                    project_id: project_id.to_owned(),
                    root_id: root_id.to_owned(),
                },
            ),
        }
    }

    pub fn git_sync_remote(&self, project_id: &str, root_id: &str, remote: &str) -> AppResult<()> {
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .git_sync_remote(project_id, root_id, remote),
            host => {
                self.remote_git_simple(
                    host,
                    project_id,
                    GitOpRequest::Pull {
                        project_id: project_id.to_owned(),
                        root_id: root_id.to_owned(),
                    },
                )?;
                self.remote_git_simple(
                    host,
                    project_id,
                    GitOpRequest::Push {
                        project_id: project_id.to_owned(),
                        root_id: root_id.to_owned(),
                    },
                )
            }
        }
    }

    pub fn git_continue_rebase(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Continuing a rebase"));
        }
        self.inner.engine.git_continue_rebase(project_id, root_id)
    }

    pub fn git_continue_cherry_pick(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Continuing a cherry-pick"));
        }
        self.inner
            .engine
            .git_continue_cherry_pick(project_id, root_id)
    }

    pub fn git_continue_revert(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Continuing a revert"));
        }
        self.inner.engine.git_continue_revert(project_id, root_id)
    }

    pub fn git_abort_sequence(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Aborting a Git sequence"));
        }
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
        match self.host_for_project(project_id) {
            HostId::Local => Ok(self
                .inner
                .engine
                .git_worktrees(project_id, root_id, known_projects)?
                .into_iter()
                .map(ProjectWorktree::from_engine)
                .collect()),
            host => self.remote_git_worktrees(host, project_id, root_id),
        }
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
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Creating worktrees"));
        }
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
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Removing worktrees"));
        }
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
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Removing a project"));
        }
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
