use sage_core::error::{AppError, AppResult};

use crate::{
    GitProcessPolicy, branches, budget, parse::is_conflicted, public_error, remote_transport,
};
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
    let branch = admit_fast_forward_pull(workspace).await?;
    let output = crate::cli::run_git_with_policy(
        workspace.root(),
        &["fetch", "-q"],
        MAX_GIT_PULL_OUTPUT_BYTES,
        process_policy,
    )
    .await?;
    remote_transport::ensure_remote_transport_success(workspace, Err(&branch), false, &output)
        .await
        .map_err(public_error::failed_fetch)?;
    let status = crate::status(workspace).await?;
    if status.behind == 0 {
        return Ok(());
    }
    if status.ahead > 0 {
        let upstream = status.upstream.as_deref().unwrap_or("the remote");
        return Err(both_have_new_commits(upstream));
    }
    let merge = crate::cli::run_git_with_policy(
        workspace.root(),
        &["merge", "-q", "--ff-only", "@{upstream}"],
        MAX_GIT_PULL_OUTPUT_BYTES,
        GitProcessPolicy::mutation(budget::UNTIL_DONE),
    )
    .await?;
    if String::from_utf8_lossy(&merge.stderr).contains("would be overwritten by merge") {
        return Err(AppError::InvalidRequest(
            "The new commits change files that you changed too. Commit or stash your changes first, then pull again"
                .into(),
        ));
    }
    crate::ensure_success(&merge)
}

pub(crate) fn both_have_new_commits(remote: &str) -> AppError {
    AppError::InvalidRequest(format!(
        "Your branch and {remote} both have new commits. Merge or rebase in a terminal, then sync again."
    ))
}

async fn admit_fast_forward_pull(workspace: &Workspace) -> AppResult<String> {
    remote_transport::admit_idle_repository(workspace, "Git pull").await?;

    let status = crate::status(workspace).await?;
    if status.changes.iter().any(is_conflicted) {
        return Err(AppError::InvalidRequest(
            "Some files still have conflicts. Resolve them first, then pull again".into(),
        ));
    }
    let branch = branches::named_branch(status.branch.as_deref())
        .filter(|_| status.upstream.is_some())
        .ok_or_else(|| {
            AppError::InvalidRequest(
                "This branch is not connected to a branch on a remote. Publish it first".into(),
            )
        })?
        .to_owned();
    Ok(branch)
}
