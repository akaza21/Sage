//! Remote `GitOpRequest` routing for `BackendRuntime`.

use std::path::PathBuf;

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::FileDiff;
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;
use sage_git::worktrees::Worktree;
use sage_git::{BranchDetail, LocalBranchList};
use sage_host_protocol::id::{HostId, RemotePath};
use sage_host_protocol::rpc::{
    GitOpRequest, GitOpResponse, HostRequest, HostResponse, WireGitDiffScope,
};
use sage_repo_state::RefreshReason;

use super::BackendRuntime;
use super::git::ProjectWorktree;
use super::host_router_workspace::remote_unsupported;

fn map_wire_scope(scope: Option<GitDiffScope>) -> AppResult<Option<WireGitDiffScope>> {
    match scope {
        None => Ok(None),
        Some(GitDiffScope::Staged) => Ok(Some(WireGitDiffScope::Staged)),
        Some(GitDiffScope::Unstaged) => Ok(Some(WireGitDiffScope::Unstaged)),
        Some(GitDiffScope::Commit(oid)) => Ok(Some(WireGitDiffScope::Commit { oid })),
        Some(GitDiffScope::SinceBase { base, head }) => {
            Ok(Some(WireGitDiffScope::SinceBase { base, head }))
        }
        Some(GitDiffScope::File(_)) => Err(remote_unsupported("Comparing against a local file")),
    }
}

impl BackendRuntime {
    pub(super) fn remote_git_op(
        &self,
        host_id: HostId,
        op: GitOpRequest,
    ) -> AppResult<GitOpResponse> {
        match self.call_host_blocking(host_id, HostRequest::GitOp(op))? {
            HostResponse::GitOp(resp) => Ok(resp),
            _ => Err(AppError::InvalidRequest("unexpected GitOp response".into())),
        }
    }

    pub(super) fn remote_git_diff(
        &self,
        host_id: HostId,
        project_id: &str,
        resource: &ResourceRef,
        scope: Option<GitDiffScope>,
        whole_file: bool,
    ) -> AppResult<FileDiff> {
        let scope = map_wire_scope(scope)?;
        match self.remote_git_op(
            host_id,
            GitOpRequest::Diff {
                project_id: project_id.to_owned(),
                resource: resource.clone(),
                scope,
                whole_file,
            },
        )? {
            GitOpResponse::Diff(diff) => Ok(diff),
            _ => Err(AppError::InvalidRequest("unexpected GitOp::Diff".into())),
        }
    }

    pub(super) fn remote_git_mutate_resources(
        &self,
        host_id: HostId,
        project_id: &str,
        resources: &[ResourceRef],
        action: GitFileMutationAction,
    ) -> AppResult<usize> {
        if resources.is_empty() {
            return Ok(0);
        }
        let op = match action {
            GitFileMutationAction::Stage => GitOpRequest::Stage {
                project_id: project_id.to_owned(),
                resources: resources.to_vec(),
            },
            GitFileMutationAction::Unstage => GitOpRequest::Unstage {
                project_id: project_id.to_owned(),
                resources: resources.to_vec(),
            },
            GitFileMutationAction::Discard => GitOpRequest::Discard {
                project_id: project_id.to_owned(),
                resources: resources.to_vec(),
            },
            GitFileMutationAction::KeepOurs
            | GitFileMutationAction::KeepTheirs
            | GitFileMutationAction::MarkResolved => {
                return Err(remote_unsupported("Resolving merge conflicts"));
            }
        };
        let _ = self.remote_git_op(host_id, op)?;
        self.refresh_repo_state(host_id, project_id, RefreshReason::GitMutation);
        Ok(resources.len())
    }

    pub(super) fn remote_git_change_all(
        &self,
        host_id: HostId,
        project_id: &str,
        root_id: &str,
        action: GitFileMutationAction,
    ) -> AppResult<usize> {
        let status = match self.remote_git_op(
            host_id,
            GitOpRequest::Status {
                project_id: project_id.to_owned(),
            },
        )? {
            GitOpResponse::Status(st) => st,
            _ => return Err(AppError::InvalidRequest("unexpected GitOp::Status".into())),
        };
        let Some(root) = status.roots.into_iter().find(|r| r.root_id == root_id) else {
            return Ok(0);
        };
        let resources: Vec<ResourceRef> = root
            .changes
            .into_iter()
            .filter(|c| match action {
                GitFileMutationAction::Stage | GitFileMutationAction::Discard => {
                    !c.worktree_status.is_empty()
                }
                GitFileMutationAction::Unstage => !c.index_status.is_empty(),
                GitFileMutationAction::KeepOurs
                | GitFileMutationAction::KeepTheirs
                | GitFileMutationAction::MarkResolved => false,
            })
            .map(|c| c.resource)
            .collect();
        self.remote_git_mutate_resources(host_id, project_id, &resources, action)
    }

    pub(super) fn remote_git_commit(
        &self,
        host_id: HostId,
        project_id: &str,
        root_id: &str,
        message: &str,
        amend_sha: Option<String>,
    ) -> AppResult<()> {
        let _ = self.remote_git_op(
            host_id,
            GitOpRequest::Commit {
                project_id: project_id.to_owned(),
                root_id: root_id.to_owned(),
                message: message.to_owned(),
                amend_sha,
            },
        )?;
        self.refresh_repo_state(host_id, project_id, RefreshReason::GitMutation);
        Ok(())
    }

    pub(super) fn remote_git_branches(
        &self,
        host_id: HostId,
        project_id: &str,
        root_id: &str,
    ) -> AppResult<(LocalBranchList, Option<String>)> {
        match self.remote_git_op(
            host_id,
            GitOpRequest::Branches {
                project_id: project_id.to_owned(),
                root_id: root_id.to_owned(),
            },
        )? {
            GitOpResponse::Branches { branches, current } => Ok((
                LocalBranchList {
                    names: branches,
                    truncated: false,
                },
                current,
            )),
            _ => Err(AppError::InvalidRequest(
                "unexpected GitOp::Branches".into(),
            )),
        }
    }

    pub(super) fn remote_git_branch_details(
        &self,
        host_id: HostId,
        project_id: &str,
        root_id: &str,
    ) -> AppResult<Vec<BranchDetail>> {
        let (listed, current) = self.remote_git_branches(host_id, project_id, root_id)?;
        Ok(listed
            .names
            .into_iter()
            .map(|name| BranchDetail {
                is_current: current.as_deref() == Some(name.as_str()),
                name,
                short_sha: String::new(),
                committed_at: None,
                has_upstream: false,
                other_worktree: None,
            })
            .collect())
    }

    pub(super) fn remote_git_create_branch(
        &self,
        host_id: HostId,
        project_id: &str,
        root_id: &str,
        name: &str,
    ) -> AppResult<()> {
        let _ = self.remote_git_op(
            host_id,
            GitOpRequest::CreateBranch {
                project_id: project_id.to_owned(),
                root_id: root_id.to_owned(),
                name: name.to_owned(),
                checkout: true,
            },
        )?;
        self.refresh_repo_state(host_id, project_id, RefreshReason::GitMutation);
        Ok(())
    }

    pub(super) fn remote_git_checkout_branch(
        &self,
        host_id: HostId,
        project_id: &str,
        root_id: &str,
        branch: &str,
    ) -> AppResult<()> {
        let _ = self.remote_git_op(
            host_id,
            GitOpRequest::CheckoutBranch {
                project_id: project_id.to_owned(),
                root_id: root_id.to_owned(),
                branch: branch.to_owned(),
            },
        )?;
        self.refresh_repo_state(host_id, project_id, RefreshReason::GitMutation);
        Ok(())
    }

    pub(super) fn remote_git_simple(
        &self,
        host_id: HostId,
        project_id: &str,
        op: GitOpRequest,
    ) -> AppResult<()> {
        let _ = self.remote_git_op(host_id, op)?;
        self.refresh_repo_state(host_id, project_id, RefreshReason::GitMutation);
        Ok(())
    }

    pub(super) fn remote_git_worktrees(
        &self,
        host_id: HostId,
        project_id: &str,
        root_id: &str,
    ) -> AppResult<Vec<ProjectWorktree>> {
        match self.remote_git_op(
            host_id,
            GitOpRequest::Worktrees {
                project_id: project_id.to_owned(),
                root_id: root_id.to_owned(),
            },
        )? {
            GitOpResponse::Worktrees { worktrees_json } => Ok(worktrees_json
                .into_iter()
                .filter_map(|v| {
                    let path = PathBuf::from(v.get("path")?.as_str()?);
                    let branch = v.get("branch").and_then(|b| b.as_str()).map(str::to_owned);
                    let is_main = v.get("isMain").and_then(|b| b.as_bool()).unwrap_or(false);
                    let missing = v.get("missing").and_then(|b| b.as_bool()).unwrap_or(false);
                    let opens = v.get("opens").and_then(|s| s.as_str()).map(str::to_owned);
                    let used_by = v
                        .get("usedBy")
                        .and_then(|a| a.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|s| s.as_str().map(str::to_owned))
                                .collect()
                        })
                        .unwrap_or_default();
                    Some(ProjectWorktree {
                        worktree: Worktree {
                            path,
                            is_main,
                            is_open_here: false,
                            head: None,
                            branch,
                            locked: false,
                            missing,
                        },
                        opens,
                        used_by,
                    })
                })
                .collect()),
            _ => Err(AppError::InvalidRequest(
                "unexpected GitOp::Worktrees".into(),
            )),
        }
    }

    pub async fn clone_repository_on_host(
        &self,
        host_id: HostId,
        address: &str,
        parent: RemotePath,
    ) -> AppResult<RemotePath> {
        match self
            .call_host(
                host_id,
                HostRequest::GitOp(GitOpRequest::Clone {
                    url: address.to_owned(),
                    parent_dir: parent,
                }),
            )
            .await?
        {
            HostResponse::GitOp(GitOpResponse::Clone { cloned_path }) => Ok(cloned_path),
            _ => Err(AppError::InvalidRequest("unexpected GitOp::Clone".into())),
        }
    }
}
