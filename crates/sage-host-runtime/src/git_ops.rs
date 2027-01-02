//! Git CLI scoped diffs, mutations, branches, and remote operations over `sage-git`.

use std::future::Future;

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{DiffLine, FileDiff};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;
use sage_git::blocks::{BlockAction, change_block, file_blocks};
use sage_git::branch_diff::files_since_base;
use sage_git::commit_graph::{
    GraphCursor, GraphPage, MAX_GRAPH_PAGE, commit_files, commit_graph, commit_graph_with_refs,
    graph_refs,
};
use sage_git::diff::GitDiffScope;
use sage_git::file_history::{FileCommit, file_history};
use sage_git::stash::{self, StashApplied, StashList};
use sage_repo_state::RefreshReason;
use sage_workspace::Workspace;

use crate::local_engine::LocalHostEngine;

pub(crate) fn log_interrupted(error: &AppError) {
    if matches!(
        error,
        AppError::GitTimedOut { .. }
            | AppError::GitEffectUnknown(_)
            | AppError::GitContainment { .. }
    ) {
        tracing::warn!(%error, "Git did not finish");
    }
}

impl LocalHostEngine {
    pub(crate) fn block_on_tokio<F>(&self, fut: F) -> F::Output
    where
        F: Future + Send,
        F::Output: Send,
    {
        self.block_on_tokio_fn(move || fut)
    }

    pub(crate) fn block_on_tokio_fn<T, F, Fut>(&self, make_fut: F) -> T
    where
        T: Send,
        F: FnOnce() -> Fut + Send,
        Fut: Future<Output = T>,
    {
        if tokio::runtime::Handle::try_current().is_ok() {
            std::thread::scope(|s| {
                let handle = s.spawn(|| self.inner.tokio.block_on(make_fut()));
                match handle.join() {
                    Ok(out) => out,
                    Err(payload) => std::panic::resume_unwind(payload),
                }
            })
        } else {
            self.inner.tokio.block_on(make_fut())
        }
    }

    pub(crate) fn after_workspace_edit<T>(&self, project_id: &str, result: T) -> T {
        sage_workspace::dir_cache::invalidate_project(project_id);
        self.repo_state()
            .refresh(project_id, RefreshReason::WorkspaceEdit);
        result
    }

    pub(crate) fn after_git_mutation<T>(&self, project_id: &str, result: T) -> T {
        self.repo_state()
            .refresh(project_id, RefreshReason::GitMutation);
        result
    }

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
        self.block_on_tokio(sage_git::diff::scoped_file_diff(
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
        self.block_on_tokio(history)
    }

    pub fn graph_refs(&self, project_id: &str, root_id: &str) -> AppResult<Vec<u8>> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.block_on_tokio(graph_refs(&workspace))
    }

    pub fn commit_graph(
        &self,
        project_id: &str,
        root_id: &str,
        from: Option<GraphCursor>,
    ) -> AppResult<GraphPage> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        let page = commit_graph(&workspace, from, MAX_GRAPH_PAGE);
        self.block_on_tokio(page)
    }

    pub fn commit_graph_with_refs(
        &self,
        project_id: &str,
        root_id: &str,
        refs: &[u8],
        count: usize,
    ) -> AppResult<GraphPage> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        let page = commit_graph_with_refs(&workspace, refs, count);
        self.block_on_tokio(page)
    }

    pub fn commit_files(
        &self,
        project_id: &str,
        root_id: &str,
        oid: &str,
    ) -> AppResult<(Vec<FileChange>, bool)> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        let files = commit_files(&workspace, oid);
        self.block_on_tokio(files)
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
        self.block_on_tokio(files)
    }

    pub fn git_whole_file_diff(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        scope: Option<GitDiffScope>,
    ) -> AppResult<FileDiff> {
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        self.block_on_tokio(sage_git::diff::whole_file_diff(&workspace, resource, scope))
            .inspect_err(log_interrupted)
    }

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

    pub(crate) fn git_mutation<T, F, Fut>(
        &self,
        project_id: &str,
        root_id: &str,
        op: F,
    ) -> AppResult<T>
    where
        T: Send,
        F: FnOnce(Workspace) -> Fut + Send,
        Fut: Future<Output = AppResult<T>>,
    {
        let _hold = self.repo_state().hold_refresh(project_id);
        let _writer = self.git_writer();
        self.git_side_work(project_id, root_id, op)
    }

    pub(crate) fn git_side_work<T, F, Fut>(
        &self,
        project_id: &str,
        root_id: &str,
        op: F,
    ) -> AppResult<T>
    where
        T: Send,
        F: FnOnce(Workspace) -> Fut + Send,
        Fut: Future<Output = AppResult<T>>,
    {
        let result = self
            .workspace_for_root(project_id, root_id)
            .and_then(|workspace| self.block_on_tokio_fn(move || op(workspace)))
            .inspect_err(log_interrupted);
        self.after_git_mutation(project_id, result)
    }

    pub(crate) fn git_batch(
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

    pub fn git_change_all(
        &self,
        project_id: &str,
        root_id: &str,
        action: GitFileMutationAction,
    ) -> AppResult<usize> {
        self.git_mutation(project_id, root_id, |ws| async move {
            sage_git::batch::mutate_all(&ws, action).await
        })
    }

    pub fn git_stage_all_to_commit(&self, project_id: &str, root_id: &str) -> AppResult<usize> {
        self.git_mutation(project_id, root_id, |ws| async move {
            sage_git::batch::stage_all_to_commit(&ws).await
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

    pub fn git_branches(
        &self,
        project_id: &str,
        root_id: &str,
    ) -> AppResult<sage_git::LocalBranchList> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.block_on_tokio(sage_git::list_local_branches(&workspace))
            .inspect_err(log_interrupted)
    }

    pub fn git_merge_message(&self, project_id: &str, root_id: &str) -> AppResult<String> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        let message = sage_git::merge_commit::prepared_message(&workspace);
        self.block_on_tokio(message)
    }

    pub fn git_stashes(&self, project_id: &str, root_id: &str) -> AppResult<StashList> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.block_on_tokio(stash::list_stashes(&workspace))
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
}
