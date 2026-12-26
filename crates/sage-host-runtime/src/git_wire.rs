//! Wire `GitOpRequest` dispatch handler.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;
use sage_host_protocol::id::RemotePath;
use sage_host_protocol::rpc::{GitOpRequest, GitOpResponse, HostRpcError, WireGitDiffScope};
use sage_repo_state::RefreshReason;

use crate::local_engine::{LocalHostEngine, map_app_error};

pub(crate) fn handle_git_op(
    engine: &LocalHostEngine,
    req: GitOpRequest,
) -> Result<GitOpResponse, HostRpcError> {
    match req {
        GitOpRequest::Status { project_id } => {
            let status = engine
                .block_on_tokio(
                    engine
                        .repo_state()
                        .refresh_and_wait(&project_id, RefreshReason::UserRefresh),
                )
                .or_else(|| engine.repo_state().snapshot(&project_id))
                .map(|s| s.status.clone())
                .ok_or_else(|| HostRpcError::NotFound {
                    message: format!("no repository status for project '{project_id}'"),
                })?;
            Ok(GitOpResponse::Status(status))
        }
        GitOpRequest::Diff {
            project_id,
            resource,
            scope,
            whole_file,
        } => {
            let scope = scope.map(map_diff_scope);
            let diff = if whole_file {
                engine.git_whole_file_diff(&project_id, &resource, scope)
            } else {
                engine.git_scoped_file_diff(&project_id, &resource, scope)
            }
            .map_err(map_app_error)?;
            Ok(GitOpResponse::Diff(diff))
        }
        GitOpRequest::Stage {
            project_id,
            resources,
        } => mutate_wire_resources(
            engine,
            &project_id,
            &resources,
            GitFileMutationAction::Stage,
        ),
        GitOpRequest::Unstage {
            project_id,
            resources,
        } => mutate_wire_resources(
            engine,
            &project_id,
            &resources,
            GitFileMutationAction::Unstage,
        ),
        GitOpRequest::Discard {
            project_id,
            resources,
        } => mutate_wire_resources(
            engine,
            &project_id,
            &resources,
            GitFileMutationAction::Discard,
        ),
        GitOpRequest::Commit {
            project_id,
            root_id,
            message,
            amend_sha,
        } => {
            match amend_sha {
                Some(sha) => engine.git_amend(&project_id, &root_id, &sha, Some(&message)),
                None => engine.git_commit(&project_id, &root_id, &message),
            }
            .map_err(map_app_error)?;
            Ok(GitOpResponse::Ack)
        }
        GitOpRequest::Branches {
            project_id,
            root_id,
        } => {
            let listed = engine
                .git_branches(&project_id, &root_id)
                .map_err(map_app_error)?;
            let current = engine.repo_state().snapshot(&project_id).and_then(|s| {
                s.status
                    .roots
                    .iter()
                    .find(|r| r.root_id == root_id)
                    .and_then(|r| r.branch.clone())
            });
            Ok(GitOpResponse::Branches {
                branches: listed.names,
                current,
            })
        }
        GitOpRequest::CreateBranch {
            project_id,
            root_id,
            name,
            checkout: _,
        } => {
            engine
                .git_create_branch(&project_id, &root_id, &name, None)
                .map_err(map_app_error)?;
            Ok(GitOpResponse::Ack)
        }
        GitOpRequest::CheckoutBranch {
            project_id,
            root_id,
            branch,
        } => {
            engine
                .git_checkout_branch(&project_id, &root_id, &branch)
                .map_err(map_app_error)?;
            Ok(GitOpResponse::Ack)
        }
        GitOpRequest::Fetch {
            project_id,
            root_id,
        } => {
            engine
                .git_fetch_remote(&project_id, &root_id, "origin")
                .map_err(map_app_error)?;
            Ok(GitOpResponse::Ack)
        }
        GitOpRequest::Pull {
            project_id,
            root_id,
        } => {
            engine
                .git_pull(&project_id, &root_id)
                .map_err(map_app_error)?;
            Ok(GitOpResponse::Ack)
        }
        GitOpRequest::Push {
            project_id,
            root_id,
        } => {
            engine
                .git_push_remote(&project_id, &root_id, "origin")
                .map_err(map_app_error)?;
            Ok(GitOpResponse::Ack)
        }
        GitOpRequest::Worktrees {
            project_id,
            root_id,
        } => {
            let worktrees = engine
                .git_worktrees(&project_id, &root_id, std::slice::from_ref(&project_id))
                .map_err(map_app_error)?;
            let worktrees_json = worktrees
                .into_iter()
                .map(|wt| {
                    serde_json::json!({
                        "path": wt.worktree.path.to_string_lossy(),
                        "branch": wt.worktree.branch,
                        "isMain": wt.worktree.is_main,
                        "missing": wt.worktree.missing,
                        "opens": wt.opens,
                        "usedBy": wt.used_by,
                    })
                })
                .collect();
            Ok(GitOpResponse::Worktrees { worktrees_json })
        }
        GitOpRequest::Clone { url, parent_dir } => {
            let path = engine
                .clone_repository(
                    &url,
                    Path::new(parent_dir.as_str()),
                    Arc::new(AtomicBool::new(false)),
                    |_| {},
                )
                .map_err(map_app_error)?;
            let cloned_path =
                RemotePath::new(path.to_string_lossy().into_owned()).map_err(|err| {
                    HostRpcError::InvalidRequest {
                        message: err.to_string(),
                    }
                })?;
            Ok(GitOpResponse::Clone { cloned_path })
        }
    }
}

fn mutate_wire_resources(
    engine: &LocalHostEngine,
    project_id: &str,
    resources: &[ResourceRef],
    action: GitFileMutationAction,
) -> Result<GitOpResponse, HostRpcError> {
    let Some(first) = resources.first() else {
        return Ok(GitOpResponse::Ack);
    };
    engine
        .git_change_files(project_id, &first.root_id, resources, action)
        .map_err(map_app_error)?;
    Ok(GitOpResponse::Ack)
}

fn map_diff_scope(scope: WireGitDiffScope) -> GitDiffScope {
    match scope {
        WireGitDiffScope::Staged => GitDiffScope::Staged,
        WireGitDiffScope::Unstaged => GitDiffScope::Unstaged,
        WireGitDiffScope::Commit { oid } => GitDiffScope::Commit(oid),
        WireGitDiffScope::SinceBase { base, head } => GitDiffScope::SinceBase { base, head },
    }
}
