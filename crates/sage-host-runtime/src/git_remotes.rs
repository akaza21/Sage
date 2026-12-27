//! Git branch operations, remote fetch/push/sync, and sequence continuation/abort.

use std::future::Future;

use sage_acp_runtime::repository_mutation_guard::{RepositoryOperation, with_idle_repository};
use sage_core::error::AppResult;
use sage_git::BranchDetail;
use sage_workspace::Workspace;

use crate::git_ops::log_interrupted;
use crate::local_engine::LocalHostEngine;

impl LocalHostEngine {
    pub fn git_checkout_branch(
        &self,
        project_id: &str,
        root_id: &str,
        branch: &str,
    ) -> AppResult<()> {
        let branch = branch.to_owned();
        self.git_mutation(project_id, root_id, |ws| async move {
            self.while_no_agent_works(&ws, || {
                sage_git::checkout::checkout_listed_local_branch(&ws, &branch)
            })
            .await
        })
    }

    pub fn git_branch_details(
        &self,
        project_id: &str,
        root_id: &str,
    ) -> AppResult<Vec<BranchDetail>> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.block_on_tokio(sage_git::list_branches_by_last_commit(&workspace))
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
            self.while_no_agent_works(&ws, || {
                sage_git::branch_create::switch_to_new_branch(&ws, &branch, from.as_deref())
            })
            .await
        })
    }

    async fn while_no_agent_works<Fut: Future<Output = AppResult<()>>>(
        &self,
        workspace: &Workspace,
        switch: impl FnOnce() -> Fut,
    ) -> AppResult<()> {
        with_idle_repository(
            self.database(),
            workspace,
            RepositoryOperation::SWITCH_BRANCHES,
            switch,
        )
        .await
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

    pub fn git_push_remote(&self, project_id: &str, root_id: &str, remote: &str) -> AppResult<()> {
        let remote = remote.to_owned();
        let result = self.git_side_work(project_id, root_id, |ws| async move {
            sage_git::remote_transport::push_listed_remote(&ws, &remote).await
        });
        self.repo_state().refresh_branch_pull_requests();
        result
    }

    pub fn git_sync_remote(&self, project_id: &str, root_id: &str, remote: &str) -> AppResult<()> {
        let _writer = self.git_writer();
        let remote = remote.to_owned();
        let result = self.git_side_work(project_id, root_id, |ws| async move {
            sage_git::remote_transport::sync_listed_remote(&ws, &remote).await
        });
        self.repo_state().refresh_branch_pull_requests();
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
