//! Wire `GitOpRequest` dispatch handler.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::resource::ResourceRef;
use sage_git::blocks::BlockAction;
use sage_git::diff::GitDiffScope;
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::id::RemotePath;
use sage_host_protocol::rpc::{
    GitOpRequest, GitOpResponse, HostRpcError, WireBlockAction, WireGitDiffScope,
};
use sage_repo_state::RefreshReason;

use crate::git_wire_pull_requests::watch_pull_requests;
use crate::git_wire_repository::{answer, handle_repository_op};
use crate::list_dir::expand_remote_path;
use crate::local_engine::{LocalHostEngine, map_app_error};

pub(crate) struct CloneAbortGuard {
    engine: Arc<LocalHostEngine>,
    clone_id: Option<String>,
}

impl CloneAbortGuard {
    pub(crate) fn for_request(engine: Arc<LocalHostEngine>, req: &GitOpRequest) -> Self {
        let clone_id = match req {
            GitOpRequest::Clone { clone_id, .. } => clone_id.clone(),
            _ => None,
        };
        Self { engine, clone_id }
    }

    pub(crate) fn disarm(&mut self) {
        self.clone_id = None;
    }
}

impl Drop for CloneAbortGuard {
    fn drop(&mut self) {
        if let Some(id) = self.clone_id.take() {
            self.engine.cancel_clone_by_id(&id);
        }
    }
}

pub(crate) fn handle_git_op(
    engine: &LocalHostEngine,
    req: GitOpRequest,
) -> Result<GitOpResponse, HostRpcError> {
    match req {
        GitOpRequest::Status {
            project_id,
            refresh,
        } => {
            let cached = (!refresh)
                .then(|| engine.repo_state().snapshot(&project_id))
                .flatten();
            let status = cached
                .or_else(|| {
                    engine.block_on_tokio(
                        engine
                            .repo_state()
                            .refresh_and_wait(&project_id, RefreshReason::UserRefresh),
                    )
                })
                .or_else(|| engine.repo_state().snapshot(&project_id))
                .map(|s| s.status.clone())
                .ok_or_else(|| HostRpcError::NotFound {
                    message: format!("no repository status for project '{project_id}'"),
                })?;
            Ok(GitOpResponse::Status(status))
        }
        GitOpRequest::WatchProject {
            project_id,
            refresh_on_file_changes,
        } => {
            let repo_state = engine.repo_state();
            repo_state.refresh_git_on_file_changes(refresh_on_file_changes);
            repo_state.watch_project(project_id.as_deref());
            if let Some(pid) = project_id.as_deref() {
                repo_state.refresh(pid, RefreshReason::ProjectActivated);
            }
            Ok(GitOpResponse::Ack)
        }
        GitOpRequest::RefreshIfChanged { project_id } => {
            engine.repo_state().refresh_if_changed(&project_id);
            Ok(GitOpResponse::Ack)
        }
        GitOpRequest::Diff {
            project_id,
            resource,
            scope,
            whole_file,
        } => {
            let scope = diff_scope(engine, &project_id, scope)?;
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
        GitOpRequest::DiscardShown {
            project_id,
            shown,
            scope,
        } => {
            let scope = diff_scope(engine, &project_id, scope)?;
            engine
                .git_discard_shown_file(&project_id, &shown, scope)
                .map_err(map_app_error)?;
            Ok(GitOpResponse::Ack)
        }
        GitOpRequest::ChangeAll {
            project_id,
            root_id,
            action,
        } => {
            let count = engine
                .git_change_all(&project_id, &root_id, action)
                .map_err(map_app_error)?;
            Ok(GitOpResponse::Count { count })
        }
        GitOpRequest::StageAllToCommit {
            project_id,
            root_id,
        } => {
            let count = engine
                .git_stage_all_to_commit(&project_id, &root_id)
                .map_err(map_app_error)?;
            Ok(GitOpResponse::Count { count })
        }
        GitOpRequest::Commit {
            project_id,
            root_id,
            message,
            amend_sha,
        } => {
            match amend_sha {
                Some(sha) => engine.git_amend(&project_id, &root_id, &sha, message.as_deref()),
                None => engine.git_commit(
                    &project_id,
                    &root_id,
                    message.as_deref().unwrap_or_default(),
                ),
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
            from,
        } => {
            engine
                .git_create_branch(&project_id, &root_id, &name, from.as_deref())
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
            remote,
        } => {
            engine
                .git_fetch_remote(&project_id, &root_id, &remote)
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
            remote,
        } => {
            engine
                .git_push_remote(&project_id, &root_id, &remote)
                .map_err(map_app_error)?;
            Ok(GitOpResponse::Ack)
        }
        GitOpRequest::Sync {
            project_id,
            root_id,
            remote,
        } => {
            engine
                .git_sync_remote(&project_id, &root_id, &remote)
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
            let worktrees_json = worktrees.iter().map(serde_json::to_value);
            let worktrees_json = worktrees_json.collect::<Result<_, _>>().map_err(|error| {
                HostRpcError::InvalidRequest {
                    message: error.to_string(),
                }
            })?;
            Ok(GitOpResponse::Worktrees { worktrees_json })
        }
        GitOpRequest::Clone {
            url,
            parent_dir,
            clone_id,
        } => {
            let parent_path = expand_remote_path(parent_dir.as_str())?;
            let progress_engine = engine.clone();
            let progress_id = clone_id.clone();
            let last_sent = Arc::new(Mutex::new(Option::<Instant>::None));
            let path = engine
                .clone_repository_named(
                    clone_id,
                    &url,
                    &parent_path,
                    Arc::new(AtomicBool::new(false)),
                    move |line| {
                        let Some(id) = progress_id.as_ref() else {
                            return;
                        };
                        let now = Instant::now();
                        let should_emit = {
                            let mut guard = last_sent
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            if guard
                                .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(120))
                            {
                                *guard = Some(now);
                                true
                            } else {
                                false
                            }
                        };
                        if should_emit {
                            progress_engine.emit(HostEvent::CloneProgress {
                                clone_id: id.clone(),
                                line: line.trim_start_matches("remote: ").to_owned(),
                            });
                        }
                    },
                )
                .map_err(map_app_error)?;
            let clean = sage_core::win32_path::simplified(&path);
            let cloned_path =
                RemotePath::new(clean.to_string_lossy().into_owned()).map_err(|err| {
                    HostRpcError::InvalidRequest {
                        message: err.to_string(),
                    }
                })?;
            Ok(GitOpResponse::Clone { cloned_path })
        }
        GitOpRequest::FileHistory {
            project_id,
            resource,
            count,
        } => answer(engine.file_commits(&project_id, &resource, count)),
        GitOpRequest::ChangeBlock {
            project_id,
            resource,
            lines,
            action,
        } => {
            let action = match action {
                WireBlockAction::Stage => BlockAction::Stage,
                WireBlockAction::Unstage => BlockAction::Unstage,
                WireBlockAction::Undo => BlockAction::Undo,
            };
            answer(engine.git_change_block(&project_id, &resource, lines, action))
        }
        GitOpRequest::ResolveConflict {
            project_id,
            resource,
            action,
            confirmed,
        } => answer(engine.git_resolve_conflict(&project_id, &resource, action, confirmed)),
        GitOpRequest::PullRequests { actions } => answer(Ok(watch_pull_requests(engine, actions))),
        GitOpRequest::Repository {
            project_id,
            root_id,
            action,
        } => handle_repository_op(engine, &project_id, &root_id, action),
        GitOpRequest::CancelClone { clone_id } => {
            engine.cancel_clone_by_id(&clone_id);
            Ok(GitOpResponse::Ack)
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
        return Ok(GitOpResponse::Count { count: 0 });
    };
    let count = engine
        .git_change_files(project_id, &first.root_id, resources, action)
        .map_err(map_app_error)?;
    Ok(GitOpResponse::Count { count })
}

fn diff_scope(
    engine: &LocalHostEngine,
    project_id: &str,
    scope: Option<WireGitDiffScope>,
) -> Result<Option<GitDiffScope>, HostRpcError> {
    let Some(scope) = scope else {
        return Ok(None);
    };
    Ok(Some(match scope {
        WireGitDiffScope::Staged => GitDiffScope::Staged,
        WireGitDiffScope::Unstaged => GitDiffScope::Unstaged,
        WireGitDiffScope::Commit { oid } => GitDiffScope::Commit(oid),
        WireGitDiffScope::SinceBase { base, head } => GitDiffScope::SinceBase { base, head },
        WireGitDiffScope::File { path } => {
            let path = PathBuf::from(path.as_str());
            engine
                .file_in_project(project_id, &path)
                .map_err(map_app_error)?;
            GitDiffScope::File(path)
        }
    }))
}
