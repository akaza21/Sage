//! Git CLI status, diff, staging, discard, and commit facade over `sage-git`.

use std::path::Path;

use sage_core::error::AppResult;
use sage_domain::editor::FileDiff;
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::ProjectRepositoryStatus;
use sage_domain::resource::ResourceRef;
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
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        self.inner
            .tokio
            .block_on(sage_git::diff::file_diff(&workspace, resource))
    }

    pub fn git_stage(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        self.inner.tokio.block_on(sage_git::mutation::mutate_file(
            &workspace,
            resource,
            GitFileMutationAction::Stage,
        ))
    }

    pub fn git_unstage(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        self.inner.tokio.block_on(sage_git::mutation::mutate_file(
            &workspace,
            resource,
            GitFileMutationAction::Unstage,
        ))
    }

    pub fn git_discard(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        self.inner.tokio.block_on(sage_git::mutation::mutate_file(
            &workspace,
            resource,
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
}
