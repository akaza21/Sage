//! Thin host-routed facade for repository state, Git CLI operations, worktrees, and clones.

use sage_core::error::AppResult;
use sage_domain::editor::{DiffLine, FileDiff};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;
use sage_git::blocks::BlockAction;
use sage_git::commit_graph::{GraphCursor, GraphPage};
use sage_git::diff::GitDiffScope;
use sage_git::file_history::FileCommit;
use sage_git::worktrees::Worktree;
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{GitOpRequest, RepositoryOp, WireBlockAction};
use sage_repo_state::RefreshReason;

use super::BackendRuntime;
use super::remote_answers::on_wire;

#[derive(Clone)]
pub struct ProjectWorktree {
    pub worktree: Worktree,
    pub opens: Option<String>,
    pub used_by: Vec<String>,
}

impl ProjectWorktree {
    pub(super) fn from_engine(w: sage_host_runtime::ProjectWorktree) -> Self {
        Self {
            worktree: w.worktree,
            opens: w.opens,
            used_by: w.used_by,
        }
    }

    pub(super) fn to_engine(&self) -> sage_host_runtime::ProjectWorktree {
        sage_host_runtime::ProjectWorktree {
            worktree: self.worktree.clone(),
            opens: self.opens.clone(),
            used_by: self.used_by.clone(),
        }
    }

    pub fn name(&self) -> String {
        if self.worktree.is_main {
            return "Main folder".into();
        }
        let path = self.worktree.path.to_string_lossy();
        path.rsplit(['/', '\\'])
            .find(|part| !part.is_empty())
            .unwrap_or(&path)
            .to_owned()
    }
}

impl BackendRuntime {
    pub fn git_file_diff(&self, project_id: &str, resource: &ResourceRef) -> AppResult<FileDiff> {
        match self.host_for_project(project_id) {
            HostId::Local => self.inner.engine.git_file_diff(project_id, resource),
            host => self.remote_git_diff(host, project_id, resource, None, false),
        }
    }

    pub fn git_scoped_file_diff(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        scope: Option<GitDiffScope>,
    ) -> AppResult<FileDiff> {
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .git_scoped_file_diff(project_id, resource, scope),
            host => self.remote_git_diff(host, project_id, resource, scope, false),
        }
    }

    pub fn file_commits(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        count: usize,
    ) -> AppResult<Vec<FileCommit>> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            return self.remote_git_value(
                host,
                GitOpRequest::FileHistory {
                    project_id: project_id.to_owned(),
                    resource: resource.clone(),
                    count,
                },
            );
        }
        self.inner.engine.file_commits(project_id, resource, count)
    }

    pub fn graph_refs(&self, project_id: &str, root_id: &str) -> AppResult<Vec<u8>> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            return self.remote_graph_refs(host, project_id, root_id);
        }
        self.inner.engine.graph_refs(project_id, root_id)
    }

    pub fn commit_graph(
        &self,
        project_id: &str,
        root_id: &str,
        from: Option<GraphCursor>,
    ) -> AppResult<GraphPage> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            let from = from.as_ref().map(on_wire).transpose()?;
            return self.remote_repository(
                host,
                project_id,
                root_id,
                RepositoryOp::CommitGraph { from },
            );
        }
        self.inner.engine.commit_graph(project_id, root_id, from)
    }

    pub fn commit_graph_with_refs(
        &self,
        project_id: &str,
        root_id: &str,
        refs: &[u8],
        count: usize,
    ) -> AppResult<GraphPage> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            let refs = refs.to_vec();
            return self.remote_repository(
                host,
                project_id,
                root_id,
                RepositoryOp::CommitGraphWithRefs { refs, count },
            );
        }
        self.inner
            .engine
            .commit_graph_with_refs(project_id, root_id, refs, count)
    }

    pub fn commit_files(
        &self,
        project_id: &str,
        root_id: &str,
        oid: &str,
    ) -> AppResult<(Vec<FileChange>, bool)> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            return self.remote_repository(
                host,
                project_id,
                root_id,
                RepositoryOp::CommitFiles {
                    oid: oid.to_owned(),
                },
            );
        }
        self.inner.engine.commit_files(project_id, root_id, oid)
    }
    pub fn files_since_base(
        &self,
        project_id: &str,
        root_id: &str,
        base: &str,
        head: &str,
    ) -> AppResult<(Vec<FileChange>, bool)> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            return self.remote_repository(
                host,
                project_id,
                root_id,
                RepositoryOp::FilesSinceBase {
                    base: base.to_owned(),
                    head: head.to_owned(),
                },
            );
        }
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
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .git_whole_file_diff(project_id, resource, scope),
            host => self.remote_git_diff(host, project_id, resource, scope, true),
        }
    }

    fn invalidate_proj_if_ok<T>(&self, host: HostId, pid: &str, res: AppResult<T>) -> AppResult<T> {
        if res.is_ok() {
            self.shared_diff_cache().invalidate_project(host, pid);
        }
        res
    }

    fn invalidate_res_if_ok<T>(
        &self,
        host: HostId,
        pid: &str,
        resource: &ResourceRef,
        res: AppResult<T>,
    ) -> AppResult<T> {
        if res.is_ok() {
            self.shared_diff_cache()
                .invalidate_resource(host, pid, resource);
        }
        res
    }

    pub fn git_change_block(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        lines: Vec<DiffLine>,
        action: BlockAction,
    ) -> AppResult<()> {
        let host = self.host_for_project(project_id);
        let res = if host.is_remote() {
            let action = match action {
                BlockAction::Stage => WireBlockAction::Stage,
                BlockAction::Unstage => WireBlockAction::Unstage,
                BlockAction::Undo => WireBlockAction::Undo,
            };
            let changed = self.remote_git_value(
                host,
                GitOpRequest::ChangeBlock {
                    project_id: project_id.to_owned(),
                    resource: resource.clone(),
                    lines,
                    action,
                },
            );
            self.refresh_repo_state(host, project_id, RefreshReason::GitMutation);
            changed
        } else {
            self.inner
                .engine
                .git_change_block(project_id, resource, lines, action)
        };
        self.invalidate_res_if_ok(host, project_id, resource, res)
    }

    pub fn git_discard_shown_file(
        &self,
        project_id: &str,
        shown: &FileDiff,
        scope: Option<GitDiffScope>,
    ) -> AppResult<()> {
        let host = self.host_for_project(project_id);
        let res = match host {
            HostId::Local => self
                .inner
                .engine
                .git_discard_shown_file(project_id, shown, scope),
            remote => self.remote_git_discard_shown_file(remote, project_id, shown, scope),
        };
        self.invalidate_res_if_ok(host, project_id, &shown.resource, res)
    }

    pub fn git_change_all(
        &self,
        project_id: &str,
        root_id: &str,
        action: GitFileMutationAction,
    ) -> AppResult<usize> {
        let host = self.host_for_project(project_id);
        let res = match host {
            HostId::Local => self
                .inner
                .engine
                .git_change_all(project_id, root_id, action),
            remote => self.remote_git_change_all(remote, project_id, root_id, action),
        };
        self.invalidate_proj_if_ok(host, project_id, res)
    }

    pub fn git_stage_all_to_commit(&self, project_id: &str, root_id: &str) -> AppResult<usize> {
        let host = self.host_for_project(project_id);
        let res = match host {
            HostId::Local => self
                .inner
                .engine
                .git_stage_all_to_commit(project_id, root_id),
            remote => self.remote_git_stage_all_to_commit(remote, project_id, root_id),
        };
        self.invalidate_proj_if_ok(host, project_id, res)
    }

    pub fn git_change_files(
        &self,
        project_id: &str,
        root_id: &str,
        resources: &[ResourceRef],
        action: GitFileMutationAction,
    ) -> AppResult<usize> {
        let host = self.host_for_project(project_id);
        let res = match host {
            HostId::Local => self
                .inner
                .engine
                .git_change_files(project_id, root_id, resources, action),
            remote => self.remote_git_mutate_resources(remote, project_id, resources, action),
        };
        if res.is_ok() {
            for resource in resources {
                self.shared_diff_cache()
                    .invalidate_resource(host, project_id, resource);
            }
        }
        res
    }

    pub fn git_mutate_file(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        action: GitFileMutationAction,
    ) -> AppResult<()> {
        let host = self.host_for_project(project_id);
        let res = match host {
            HostId::Local => self
                .inner
                .engine
                .git_mutate_file(project_id, resource, action),
            remote => self
                .remote_git_mutate_resources(
                    remote,
                    project_id,
                    std::slice::from_ref(resource),
                    action,
                )
                .map(|_| ()),
        };
        self.invalidate_res_if_ok(host, project_id, resource, res)
    }

    pub fn git_stage(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        self.git_mutate_file(project_id, resource, GitFileMutationAction::Stage)
    }

    pub fn git_unstage(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        self.git_mutate_file(project_id, resource, GitFileMutationAction::Unstage)
    }

    pub fn git_commit(&self, project_id: &str, root_id: &str, message: &str) -> AppResult<()> {
        let host = self.host_for_project(project_id);
        let res = match host {
            HostId::Local => self.inner.engine.git_commit(project_id, root_id, message),
            remote => self.remote_git_commit(remote, project_id, root_id, Some(message), None),
        };
        self.invalidate_proj_if_ok(host, project_id, res)
    }

    pub fn git_amend(
        &self,
        project_id: &str,
        root_id: &str,
        expected_head_oid: &str,
        message: Option<&str>,
    ) -> AppResult<()> {
        let host = self.host_for_project(project_id);
        let res = match host {
            HostId::Local => {
                self.inner
                    .engine
                    .git_amend(project_id, root_id, expected_head_oid, message)
            }
            remote => self.remote_git_commit(
                remote,
                project_id,
                root_id,
                message,
                Some(expected_head_oid.to_owned()),
            ),
        };
        self.invalidate_proj_if_ok(host, project_id, res)
    }

    pub fn git_undo_last_commit(
        &self,
        project_id: &str,
        root_id: &str,
        expected_head_oid: &str,
    ) -> AppResult<String> {
        let host = self.host_for_project(project_id);
        let res = if host.is_remote() {
            self.remote_repository(
                host,
                project_id,
                root_id,
                RepositoryOp::UndoLastCommit {
                    shown_sha: expected_head_oid.to_owned(),
                },
            )
        } else {
            self.inner
                .engine
                .git_undo_last_commit(project_id, root_id, expected_head_oid)
        };
        self.invalidate_proj_if_ok(host, project_id, res)
    }
}
