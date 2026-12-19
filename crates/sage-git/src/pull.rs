use sage_core::error::{AppError, AppResult};

use crate::{branches, budget, conflict};
use sage_workspace::Workspace;

const MAX_GIT_PULL_OUTPUT_BYTES: usize = 64 * 1024;

pub async fn pull_fast_forward(workspace: &Workspace) -> AppResult<()> {
    pull_fast_forward_with_policy(
        workspace,
        crate::GitProcessPolicy::remote_transport(budget::REMOTE),
    )
    .await
}

pub(crate) async fn pull_fast_forward_with_policy(
    workspace: &Workspace,
    process_policy: crate::GitProcessPolicy,
) -> AppResult<()> {
    admit_fast_forward_pull(workspace).await?;
    let output = crate::cli::run_git_with_policy(
        workspace.root(),
        &["pull", "-q", "--ff-only"],
        MAX_GIT_PULL_OUTPUT_BYTES,
        process_policy,
    )
    .await?;
    crate::ensure_success(&output)
}

async fn admit_fast_forward_pull(workspace: &Workspace) -> AppResult<()> {
    if !matches!(
        crate::workspace::repository_boundary(workspace).await?,
        crate::RepositoryBoundary::Exact
    ) {
        return Err(AppError::InvalidRequest(
            "Git pull requires a Project root that equals the repository top level".into(),
        ));
    }
    if conflict::merge_in_progress(workspace).await?
        || conflict::rebase_in_progress(workspace).await?
        || conflict::cherry_pick_in_progress(workspace).await?
        || conflict::revert_in_progress(workspace).await?
    {
        return Err(AppError::InvalidRequest(
            "Git pull cannot run during an in-progress merge, rebase, cherry-pick, or revert"
                .into(),
        ));
    }

    let status = crate::status(workspace).await?;
    if status.truncated || !status.changes.is_empty() {
        return Err(AppError::InvalidRequest(
            "Git pull requires no local changes and a complete repository projection".into(),
        ));
    }
    if branches::named_branch(status.branch.as_deref()).is_none() || status.upstream.is_none() {
        return Err(AppError::InvalidRequest(
            "Git pull requires a current named branch with an upstream".into(),
        ));
    }
    if status.behind == 0 || status.ahead != 0 {
        return Err(AppError::InvalidRequest(
            "Git pull requires a branch that is behind its upstream without local divergence"
                .into(),
        ));
    }
    Ok(())
}
