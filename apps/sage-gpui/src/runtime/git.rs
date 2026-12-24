//! Git CLI scoped diffs, single/batch mutations, branches, remotes, and sequence facade over
//! `sage-git`. Status is never read here: every mutation ends with one coalesced
//! `sage-repo-state` refresh, whatever its outcome.

use std::future::Future;

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{DiffLine, FileDiff};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;
use sage_git::BranchDetail;
use sage_git::blocks::{BlockAction, change_block, file_blocks};
use sage_git::branch_diff::files_since_base;
use sage_git::commit_graph::{
    GraphCursor, GraphPage, MAX_GRAPH_PAGE, commit_files, commit_graph, graph_refs,
};
use sage_git::diff::GitDiffScope;
use sage_git::file_history::{FileCommit, file_history};
use sage_git::stash::{self, StashApplied, StashList};
use sage_workspace::Workspace;

use super::BackendRuntime;

fn log_interrupted(error: &AppError) {
    if matches!(
        error,
        AppError::GitTimedOut { .. }
            | AppError::GitEffectUnknown(_)
            | AppError::GitContainment { .. }
    ) {
        tracing::warn!(%error, "Git did not finish");
    }
}

impl BackendRuntime {
    pub fn git_file_diff(&self, project_id: &str, resource: &ResourceRef) -> AppResult<FileDiff> {
        self.git_scoped_file_diff(project_id, resource, None)
    }

    pub fn git_scoped_file_diff(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        scope: Option<GitDiffScope>,
    ) -> AppResult<FileDiff> {
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        self.inner
            .tokio
            .block_on(sage_git::diff::scoped_file_diff(
                &workspace, resource, scope,
            ))
            .inspect_err(log_interrupted)
    }

    pub fn file_commits(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        count: usize,
    ) -> AppResult<Vec<FileCommit>> {
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        let history = file_history(&workspace, &resource.relative_path, count);
        self.inner.tokio.block_on(history)
    }

    pub fn graph_refs(&self, project_id: &str, root_id: &str) -> AppResult<Vec<u8>> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner.tokio.block_on(graph_refs(&workspace))
    }

    pub fn commit_graph(
        &self,
        project_id: &str,
        root_id: &str,
        from: Option<GraphCursor>,
    ) -> AppResult<GraphPage> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        let page = commit_graph(&workspace, from, MAX_GRAPH_PAGE);
        self.inner.tokio.block_on(page)
    }

    pub fn commit_files(
        &self,
        project_id: &str,
        root_id: &str,
        oid: &str,
    ) -> AppResult<(Vec<FileChange>, bool)> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        let files = commit_files(&workspace, oid);
        self.inner.tokio.block_on(files)
    }

    pub fn files_since_base(
        &self,
        project_id: &str,
        root_id: &str,
        base: &str,
        head: &str,
    ) -> AppResult<(Vec<FileChange>, bool)> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        let files = files_since_base(&workspace, base, head);
        self.inner.tokio.block_on(files)
    }

    pub fn git_whole_file_diff(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        scope: Option<GitDiffScope>,
    ) -> AppResult<FileDiff> {
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        self.inner
            .tokio
            .block_on(sage_git::diff::whole_file_diff(&workspace, resource, scope))
            .inspect_err(log_interrupted)
    }

    /// Stages, unstages or undoes the change that shows exactly `lines`. Refused once the file no
    /// longer has that change at that place.
    pub fn git_change_block(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        lines: Vec<DiffLine>,
        action: BlockAction,
    ) -> AppResult<()> {
        let resource = resource.clone();
        let root_id = resource.root_id.clone();
        self.git_mutation(project_id, &root_id, |ws| async move {
            let shown = file_blocks(&ws, &resource, action.scope()).await?;
            let block = shown
                .diff
                .hunks
                .iter()
                .position(|hunk| hunk.lines == lines)
                .ok_or_else(|| {
                    AppError::InvalidRequest(
                        "This change moved or is partly staged. Choose Staged or Unstaged, then try again"
                            .into(),
                    )
                })?;
            change_block(&ws, &resource, &shown.version, block, action).await
        })
    }

    /// Discards the unstaged changes of a file. Refused once its diff is not the one in `shown`.
    pub fn git_discard_shown_file(
        &self,
        project_id: &str,
        shown: &FileDiff,
        scope: Option<GitDiffScope>,
    ) -> AppResult<()> {
        let resource = &shown.resource;
        if self.git_whole_file_diff(project_id, resource, scope)?.hunks != shown.hunks {
            return Err(AppError::InvalidRequest(
                "The file changed since its changes were shown. Look again first".into(),
            ));
        }
        self.git_batch(
            project_id,
            &resource.root_id,
            std::slice::from_ref(resource),
            GitFileMutationAction::Discard,
        )
        .map(|_| ())
    }

    /// Runs one Git mutation on a verified root, then refreshes the shared snapshot once.
    pub(super) fn git_mutation<T, F, Fut>(
        &self,
        project_id: &str,
        root_id: &str,
        op: F,
    ) -> AppResult<T>
    where
        F: FnOnce(Workspace) -> Fut,
        Fut: Future<Output = AppResult<T>>,
    {
        let _hold = self.inner.repo_state.hold_refresh(project_id);
        let _writer = self.git_writer();
        self.git_side_work(project_id, root_id, op)
    }

    /// Like `git_mutation`, but the snapshot can refresh meanwhile: a remote may take long, and a
    /// new worktree is another folder.
    pub(super) fn git_side_work<T, F, Fut>(
        &self,
        project_id: &str,
        root_id: &str,
        op: F,
    ) -> AppResult<T>
    where
        F: FnOnce(Workspace) -> Fut,
        Fut: Future<Output = AppResult<T>>,
    {
        let result = self
            .workspace_for_root(project_id, root_id)
            .and_then(|workspace| self.inner.tokio.block_on(op(workspace)))
            .inspect_err(log_interrupted);
        self.after_git_mutation(project_id, result)
    }

    pub fn git_mutate_file(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        action: GitFileMutationAction,
    ) -> AppResult<()> {
        let resource = resource.clone();
        let root_id = resource.root_id.clone();
        self.git_mutation(project_id, &root_id, |ws| async move {
            sage_git::mutation::mutate_file(&ws, &resource, action).await
        })
    }

    pub fn git_stage(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        self.git_mutate_file(project_id, resource, GitFileMutationAction::Stage)
    }

    pub fn git_unstage(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        self.git_mutate_file(project_id, resource, GitFileMutationAction::Unstage)
    }

    fn git_batch(
        &self,
        project_id: &str,
        root_id: &str,
        resources: &[ResourceRef],
        action: GitFileMutationAction,
    ) -> AppResult<usize> {
        let resources = resources.to_vec();
        self.git_mutation(project_id, root_id, |ws| async move {
            sage_git::batch::mutate_paths(&ws, &resources, action).await
        })
    }

    pub fn git_change_files(
        &self,
        project_id: &str,
        root_id: &str,
        resources: &[ResourceRef],
        action: GitFileMutationAction,
    ) -> AppResult<usize> {
        match resources {
            [resource] => self
                .git_mutate_file(project_id, resource, action)
                .map(|()| 0),
            _ => self.git_batch(project_id, root_id, resources, action),
        }
    }

    pub fn git_commit(&self, project_id: &str, root_id: &str, message: &str) -> AppResult<()> {
        let message = message.to_owned();
        self.git_mutation(project_id, root_id, |ws| async move {
            sage_git::commit::commit_staged(&ws, &message).await
        })
    }

    pub fn git_amend(
        &self,
        project_id: &str,
        root_id: &str,
        shown_sha: &str,
        message: Option<&str>,
    ) -> AppResult<()> {
        let (sha, message) = (shown_sha.to_owned(), message.map(str::to_owned));
        self.git_mutation(project_id, root_id, |ws| async move {
            sage_git::last_commit::amend_last_commit(&ws, &sha, message.as_deref()).await
        })
    }

    pub fn git_undo_last_commit(
        &self,
        project_id: &str,
        root_id: &str,
        shown_sha: &str,
    ) -> AppResult<String> {
        let sha = shown_sha.to_owned();
        self.git_mutation(project_id, root_id, |ws| async move {
            sage_git::last_commit::undo_last_commit(&ws, &sha).await
        })
    }

    /// Lists local branches (a read: no snapshot refresh).
    pub fn git_branches(
        &self,
        project_id: &str,
        root_id: &str,
    ) -> AppResult<sage_git::LocalBranchList> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner
            .tokio
            .block_on(sage_git::list_local_branches(&workspace))
            .inspect_err(log_interrupted)
    }

    pub fn git_merge_message(&self, project_id: &str, root_id: &str) -> AppResult<String> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        let message = sage_git::merge_commit::prepared_message(&workspace);
        self.inner.tokio.block_on(message)
    }

    pub fn git_stashes(&self, project_id: &str, root_id: &str) -> AppResult<StashList> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner
            .tokio
            .block_on(stash::list_stashes(&workspace))
            .inspect_err(log_interrupted)
    }

    pub fn git_save_stash(
        &self,
        project_id: &str,
        root_id: &str,
        message: Option<&str>,
    ) -> AppResult<()> {
        let message = message.map(str::to_owned);
        self.git_mutation(project_id, root_id, |ws| async move {
            stash::save_stash(&ws, message.as_deref(), true).await
        })
    }

    pub fn git_restore_stash(
        &self,
        project_id: &str,
        root_id: &str,
        oid: &str,
        keep: bool,
    ) -> AppResult<StashApplied> {
        let oid = oid.to_owned();
        self.git_mutation(project_id, root_id, |ws| async move {
            if keep {
                stash::apply_stash(&ws, &oid).await
            } else {
                stash::pop_stash(&ws, &oid).await
            }
        })
    }

    pub fn git_drop_stash(&self, project_id: &str, root_id: &str, oid: &str) -> AppResult<()> {
        let oid = oid.to_owned();
        self.git_mutation(project_id, root_id, |ws| async move {
            stash::drop_stash(&ws, &oid).await
        })
    }

    pub fn git_checkout_branch(
        &self,
        project_id: &str,
        root_id: &str,
        branch: &str,
    ) -> AppResult<()> {
        let branch = branch.to_owned();
        self.git_mutation(project_id, root_id, |ws| async move {
            sage_git::checkout::checkout_listed_local_branch(&ws, &branch).await
        })
    }

    pub fn git_branch_details(
        &self,
        project_id: &str,
        root_id: &str,
    ) -> AppResult<Vec<BranchDetail>> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner
            .tokio
            .block_on(sage_git::list_branches_by_last_commit(&workspace))
            .inspect_err(log_interrupted)
    }

    pub fn git_delete_merged_branch(
        &self,
        project_id: &str,
        root_id: &str,
        branch: &str,
    ) -> AppResult<()> {
        let branch = branch.to_owned();
        self.git_mutation(project_id, root_id, |ws| async move {
            sage_git::delete_merged_branch(&ws, &branch).await
        })
    }

    pub fn git_create_branch(
        &self,
        project_id: &str,
        root_id: &str,
        branch: &str,
        from: Option<&str>,
    ) -> AppResult<()> {
        let (branch, from) = (branch.to_owned(), from.map(str::to_owned));
        self.git_mutation(project_id, root_id, |ws| async move {
            sage_git::branch_create::switch_to_new_branch(&ws, &branch, from.as_deref()).await
        })
    }

    pub fn git_pull(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        let _writer = self.git_writer();
        self.git_side_work(project_id, root_id, |ws| async move {
            sage_git::pull::pull_fast_forward(&ws).await
        })
    }

    pub fn git_fetch_remote(&self, project_id: &str, root_id: &str, remote: &str) -> AppResult<()> {
        let remote = remote.to_owned();
        self.git_side_work(project_id, root_id, |ws| async move {
            sage_git::remote_transport::fetch_listed_remote(&ws, &remote).await
        })
    }

    /// Pushes, then lets the current branch's pull requests refresh (a push can open or update one).
    pub fn git_push_remote(&self, project_id: &str, root_id: &str, remote: &str) -> AppResult<()> {
        let remote = remote.to_owned();
        let result = self.git_side_work(project_id, root_id, |ws| async move {
            sage_git::remote_transport::push_listed_remote(&ws, &remote).await
        });
        self.inner.repo_state.refresh_branch_pull_requests();
        result
    }

    pub fn git_sync_remote(&self, project_id: &str, root_id: &str, remote: &str) -> AppResult<()> {
        let _writer = self.git_writer();
        let remote = remote.to_owned();
        let result = self.git_side_work(project_id, root_id, |ws| async move {
            sage_git::remote_transport::sync_listed_remote(&ws, &remote).await
        });
        self.inner.repo_state.refresh_branch_pull_requests();
        result
    }

    pub fn git_continue_rebase(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        self.git_mutation(project_id, root_id, |ws| async move {
            sage_git::conflict::continue_rebase(&ws).await
        })
    }

    pub fn git_continue_cherry_pick(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        self.git_mutation(project_id, root_id, |ws| async move {
            sage_git::conflict::continue_cherry_pick(&ws).await
        })
    }

    pub fn git_continue_revert(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        self.git_mutation(project_id, root_id, |ws| async move {
            sage_git::revert::continue_revert(&ws).await
        })
    }

    pub fn git_abort_sequence(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        self.git_mutation(project_id, root_id, |ws| async move {
            sage_git::sequence_abort::abort_in_progress(&ws).await
        })
    }
}
