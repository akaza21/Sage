use sage_core::error::{AppError, AppResult};

use crate::{
    branches::{LocalBranchList, MAX_BRANCH_NAME_BYTES, list_local_branches, named_branch},
    budget,
};
use sage_workspace::Workspace;

const MAX_GIT_CHECKOUT_OUTPUT_BYTES: usize = 64 * 1024;

pub(crate) fn admit_listed_local_branch_checkout<'a>(
    listed: &'a LocalBranchList,
    current: Option<&str>,
    requested: &str,
) -> AppResult<&'a str> {
    if requested.is_empty() || requested.len() > MAX_BRANCH_NAME_BYTES {
        return Err(AppError::InvalidRequest(
            "Git checkout branch identity exceeds its bounded contract".into(),
        ));
    }
    if named_branch(current) == Some(requested) {
        return Err(AppError::InvalidRequest(
            "Git checkout requires a different listed local branch".into(),
        ));
    }
    listed
        .names
        .iter()
        .find(|name| name.as_str() == requested)
        .map(String::as_str)
        .ok_or_else(|| {
            AppError::InvalidRequest("Git checkout requires an exact listed local branch".into())
        })
}

pub async fn checkout_listed_local_branch(workspace: &Workspace, requested: &str) -> AppResult<()> {
    checkout_listed_local_branch_with_policy(
        workspace,
        requested,
        crate::GitProcessPolicy::mutation(budget::MUTATION),
    )
    .await
}

pub(crate) async fn checkout_listed_local_branch_with_policy(
    workspace: &Workspace,
    requested: &str,
    process_policy: crate::GitProcessPolicy,
) -> AppResult<()> {
    if !matches!(
        crate::workspace::repository_boundary(workspace).await?,
        crate::RepositoryBoundary::Exact
    ) {
        return Err(AppError::InvalidRequest(
            "Git checkout requires a Project root that equals the repository top level".into(),
        ));
    }
    let unmerged =
        crate::workspace::run_git(workspace, &["ls-files", "--unmerged", "-z"], 1).await?;
    crate::ensure_success(&unmerged)?;
    if !unmerged.stdout.is_empty() || unmerged.stdout_truncated {
        return Err(AppError::InvalidRequest(
            "conflicted changes require the later conflict workflow".into(),
        ));
    }
    let listed = list_local_branches(workspace).await?;
    let status = crate::status(workspace).await?;
    let admitted =
        admit_listed_local_branch_checkout(&listed, status.branch.as_deref(), requested)?;
    let output = crate::cli::run_git_with_policy(
        workspace.root(),
        &["switch", "--no-guess", "-q", "--", admitted],
        MAX_GIT_CHECKOUT_OUTPUT_BYTES,
        process_policy,
    )
    .await?;
    crate::ensure_success(&output)?;
    Ok(())
}
