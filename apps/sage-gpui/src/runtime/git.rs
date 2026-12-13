//! Git CLI status, scoped diffs, single/batch mutations, branches, remotes, and sequence facade over `sage-git`.

use std::path::Path;

use sage_core::error::AppResult;
use sage_domain::editor::FileDiff;
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::ProjectRepositoryStatus;
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;
use sage_workbench_store::ProjectRegistryStore;
use sage_workspace::Workspace;

use super::{BackendRuntime, MAX_GIT_CHANGES};

impl BackendRuntime {
    pub fn git_status(&self, project_id: &str) -> AppResult<ProjectRepositoryStatus> {
        let roots = self.inner.database.root_records(project_id)?;
        let pairs: Vec<(String, Result<Workspace, String>)> = roots
            .iter()
            .map(|r| {
                (
                    r.id.clone(),
                    Workspace::open(project_id, &r.id, Path::new(&r.absolute_path))
                        .map_err(|e| e.to_string()),
                )
            })
            .collect();
        let mut status = self.inner.tokio.block_on(sage_git::project_status(pairs));
        for root in &mut status.roots {
            if root.changes.len() > MAX_GIT_CHANGES {
                root.changes.truncate(MAX_GIT_CHANGES);
            }
        }
        Ok(status)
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
        self.inner.tokio.block_on(sage_git::diff::scoped_file_diff(
            &workspace, resource, scope,
        ))
    }

    pub fn git_mutate_file(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        action: GitFileMutationAction,
    ) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        self.inner.tokio.block_on(sage_git::mutation::mutate_file(
            &workspace, resource, action,
        ))
    }

    pub fn git_stage(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        self.git_mutate_file(project_id, resource, GitFileMutationAction::Stage)
    }

    pub fn git_unstage(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        self.git_mutate_file(project_id, resource, GitFileMutationAction::Unstage)
    }

    pub fn git_discard(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        self.git_mutate_file(project_id, resource, GitFileMutationAction::Discard)
    }

    pub fn git_stage_paths(
        &self,
        project_id: &str,
        root_id: &str,
        resources: &[ResourceRef],
    ) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner.tokio.block_on(sage_git::batch::mutate_paths(
            &workspace,
            resources,
            GitFileMutationAction::Stage,
        ))
    }

    pub fn git_unstage_paths(
        &self,
        project_id: &str,
        root_id: &str,
        resources: &[ResourceRef],
    ) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner.tokio.block_on(sage_git::batch::mutate_paths(
            &workspace,
            resources,
            GitFileMutationAction::Unstage,
        ))
    }

    pub fn git_discard_paths(
        &self,
        project_id: &str,
        root_id: &str,
        resources: &[ResourceRef],
    ) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner.tokio.block_on(sage_git::batch::mutate_paths(
            &workspace,
            resources,
            GitFileMutationAction::Discard,
        ))
    }

    pub fn git_commit(&self, project_id: &str, root_id: &str, message: &str) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner
            .tokio
            .block_on(sage_git::commit::commit_staged(&workspace, message))
    }

    pub fn git_branches(
        &self,
        project_id: &str,
        root_id: &str,
    ) -> AppResult<sage_git::LocalBranchList> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner
            .tokio
            .block_on(sage_git::list_local_branches(&workspace))
    }

    pub fn git_checkout_branch(
        &self,
        project_id: &str,
        root_id: &str,
        branch: &str,
    ) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner
            .tokio
            .block_on(sage_git::checkout::checkout_listed_local_branch(
                &workspace, branch,
            ))
    }

    pub fn git_create_branch(
        &self,
        project_id: &str,
        root_id: &str,
        branch: &str,
    ) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner
            .tokio
            .block_on(sage_git::branch_create::create_unlisted_local_branch(
                &workspace, branch,
            ))?;
        self.inner
            .tokio
            .block_on(sage_git::checkout::checkout_listed_local_branch(
                &workspace, branch,
            ))
    }

    pub fn git_rename_branch(
        &self,
        project_id: &str,
        root_id: &str,
        from: &str,
        to: &str,
    ) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner
            .tokio
            .block_on(sage_git::branch_rename::rename_listed_local_branch(
                &workspace, from, to,
            ))
    }

    pub fn git_delete_branch(
        &self,
        project_id: &str,
        root_id: &str,
        branch: &str,
    ) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner
            .tokio
            .block_on(sage_git::branch_delete::delete_listed_local_branch(
                &workspace, branch,
            ))
    }

    pub fn git_pull(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner
            .tokio
            .block_on(sage_git::pull::pull_fast_forward(&workspace))
    }

    pub fn git_fetch_remote(&self, project_id: &str, root_id: &str, remote: &str) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner
            .tokio
            .block_on(sage_git::remote_transport::fetch_listed_remote(
                &workspace, remote,
            ))
    }

    pub fn git_push_remote(&self, project_id: &str, root_id: &str, remote: &str) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner
            .tokio
            .block_on(sage_git::remote_transport::push_listed_remote(
                &workspace, remote,
            ))
    }

    pub fn git_continue_rebase(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner
            .tokio
            .block_on(sage_git::conflict::continue_rebase(&workspace))
    }

    pub fn git_continue_cherry_pick(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner
            .tokio
            .block_on(sage_git::conflict::continue_cherry_pick(&workspace))
    }

    pub fn git_continue_revert(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner
            .tokio
            .block_on(sage_git::revert::continue_revert(&workspace))
    }

    pub fn git_abort_sequence(&self, project_id: &str, root_id: &str) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner
            .tokio
            .block_on(sage_git::sequence_abort::abort_in_progress(&workspace))
    }
}
