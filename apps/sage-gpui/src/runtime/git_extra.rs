//! Host-routed Git branch, remote, sequence, stash, and worktree operations.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use sage_core::error::{AppError, AppResult};
use sage_git::BranchDetail;
use sage_git::stash::{StashApplied, StashList};
use sage_git::worktrees::RemovedWorktree;
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{GitOpRequest, HostRequest, HostResponse, RepositoryOp};
use sage_workbench_store::CleanupOutcome;

use super::git::ProjectWorktree;
use super::host_router_git::on_wire;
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
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            return self.remote_repository(host, project_id, root_id, RepositoryOp::MergeMessage);
        }
        self.inner.engine.git_merge_message(project_id, root_id)
    }

    pub fn git_stashes(&self, project_id: &str, root_id: &str) -> AppResult<StashList> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            return self.remote_repository(host, project_id, root_id, RepositoryOp::Stashes);
        }
        self.inner.engine.git_stashes(project_id, root_id)
    }

    pub fn git_save_stash(
        &self,
        project_id: &str,
        root_id: &str,
        message: Option<&str>,
    ) -> AppResult<()> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            let message = message.map(str::to_owned);
            return self.remote_repository(
                host,
                project_id,
                root_id,
                RepositoryOp::SaveStash { message },
            );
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
        keep: bool,
    ) -> AppResult<StashApplied> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            return self.remote_repository(
                host,
                project_id,
                root_id,
                RepositoryOp::RestoreStash {
                    oid: oid.to_owned(),
                    keep,
                },
            );
        }
        self.inner
            .engine
            .git_restore_stash(project_id, root_id, oid, keep)
    }

    pub fn git_drop_stash(&self, project_id: &str, root_id: &str, oid: &str) -> AppResult<()> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            return self.remote_repository(
                host,
                project_id,
                root_id,
                RepositoryOp::DropStash {
                    oid: oid.to_owned(),
                },
            );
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
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            return self.remote_repository(
                host,
                project_id,
                root_id,
                RepositoryOp::DeleteMergedBranch {
                    branch: branch.to_owned(),
                },
            );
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
            host => self.remote_git_create_branch(host, project_id, root_id, name, from),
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
                    remote: remote.to_owned(),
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
                    remote: remote.to_owned(),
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
            host => self.remote_git_simple(
                host,
                project_id,
                GitOpRequest::Sync {
                    project_id: project_id.to_owned(),
                    root_id: root_id.to_owned(),
                    remote: remote.to_owned(),
                },
            ),
        }
    }

    pub fn git_continue_rebase(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            return self.remote_repository(host, project_id, root_id, RepositoryOp::ContinueRebase);
        }
        self.inner.engine.git_continue_rebase(project_id, root_id)
    }

    pub fn git_continue_cherry_pick(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            return self.remote_repository(
                host,
                project_id,
                root_id,
                RepositoryOp::ContinueCherryPick,
            );
        }
        self.inner
            .engine
            .git_continue_cherry_pick(project_id, root_id)
    }

    pub fn git_continue_revert(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            return self.remote_repository(host, project_id, root_id, RepositoryOp::ContinueRevert);
        }
        self.inner.engine.git_continue_revert(project_id, root_id)
    }

    pub fn git_abort_sequence(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            return self.remote_repository(host, project_id, root_id, RepositoryOp::AbortSequence);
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
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            return self.remote_repository(
                host,
                project_id,
                root_id,
                RepositoryOp::AddWorktree {
                    branch: branch.to_owned(),
                    folder: folder.to_owned(),
                },
            );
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
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            let (shown, users) = (on_wire(&shown.to_engine())?, on_wire(users)?);
            return self.remote_repository(
                host,
                project_id,
                root_id,
                RepositoryOp::RemoveWorktree { shown, users },
            );
        }
        self.inner
            .engine
            .git_remove_worktree(project_id, root_id, &shown.to_engine(), users)
    }

    pub fn unsaved_work_in_worktree(
        &self,
        project_id: &str,
        root_id: &str,
        shown: &ProjectWorktree,
    ) -> AppResult<Option<String>> {
        let host = self.host_for_project(project_id);
        let shown = shown.to_engine();
        if host.is_remote() {
            let shown = on_wire(&shown)?;
            return self.remote_repository(
                host,
                project_id,
                root_id,
                RepositoryOp::UnsavedWorktreeWork { shown },
            );
        }
        Ok(self.inner.engine.unsaved_work_in_worktree(&shown))
    }

    pub fn remove_empty_folder(
        &self,
        project_id: &str,
        root_id: &str,
        folder: &Path,
    ) -> AppResult<RemovedWorktree> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            let folder = folder.to_string_lossy().into_owned();
            return self.remote_repository(
                host,
                project_id,
                root_id,
                RepositoryOp::RemoveEmptyFolder { folder },
            );
        }
        Ok(self.inner.engine.remove_empty_folder(folder))
    }

    pub fn remove_project(&self, project_id: &str) -> AppResult<CleanupOutcome> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            let op = HostRequest::RemoveProject {
                project_id: project_id.to_owned(),
            };
            return match self.call_host_blocking(host, op)? {
                HostResponse::ChatIds { chat_ids } => Ok(CleanupOutcome {
                    deleted: chat_ids,
                    refusal: None,
                }),
                _ => Err(AppError::InvalidRequest(
                    "unexpected RemoveProject response".into(),
                )),
            };
        }
        self.inner.engine.remove_project(project_id)
    }

    pub fn refuse_worktree_in_use(
        &self,
        project_id: &str,
        root_id: &str,
        shown: &ProjectWorktree,
        users: &WorktreeUsers,
    ) -> AppResult<()> {
        let host = self.host_for_project(project_id);
        let shown = shown.to_engine();
        if host.is_remote() {
            let (shown, users) = (on_wire(&shown)?, on_wire(users)?);
            return self.remote_repository(
                host,
                project_id,
                root_id,
                RepositoryOp::CheckWorktreeIsFree { shown, users },
            );
        }
        self.inner.engine.refuse_worktree_in_use(&shown, users)
    }
}
