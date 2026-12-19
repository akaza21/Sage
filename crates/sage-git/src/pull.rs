use sage_core::error::{AppError, AppResult};

use crate::{GitProcessPolicy, branches, budget, remote_transport};
use sage_workspace::Workspace;

const MAX_GIT_PULL_OUTPUT_BYTES: usize = 64 * 1024;

pub async fn pull_fast_forward(workspace: &Workspace) -> AppResult<()> {
    pull_fast_forward_with_policy(
        workspace,
        GitProcessPolicy::remote_transport(budget::REMOTE),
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
    remote_transport::admit_idle_repository(workspace, "Git pull").await?;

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
