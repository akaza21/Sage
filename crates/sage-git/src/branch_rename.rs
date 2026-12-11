use sage_core::error::{AppError, AppResult};

use crate::{
    branches::{LocalBranchList, MAX_BRANCH_NAME_BYTES, list_local_branches, valid_branch_name},
    budget,
};
use sage_workspace::Workspace;

const MAX_GIT_RENAME_BRANCH_OUTPUT_BYTES: usize = 64 * 1024;

pub(crate) fn admit_listed_local_branch_rename<'a>(
    listed: &'a LocalBranchList,
    from: &'a str,
    to: &'a str,
) -> AppResult<(&'a str, &'a str)> {
    if from.is_empty()
        || from.len() > MAX_BRANCH_NAME_BYTES
        || !valid_branch_name(from)
        || to.is_empty()
        || to.len() > MAX_BRANCH_NAME_BYTES
        || !valid_branch_name(to)
    {
        return Err(AppError::InvalidRequest(
            "Git rename branch identity exceeds its bounded contract".into(),
        ));
    }
    if listed.truncated {
        return Err(AppError::InvalidRequest(
            "Git rename branch requires a complete local branch list".into(),
        ));
    }
    if from == to {
        return Err(AppError::InvalidRequest(
            "Git rename branch requires a different destination name".into(),
        ));
    }
    if listed.names.iter().any(|name| name == to) {
        return Err(AppError::InvalidRequest(
            "Git rename branch requires an unlisted destination name".into(),
        ));
    }
    if listed.names.iter().any(|name| name == from) {
        return Ok((from, to));
    }
    Err(AppError::InvalidRequest(
        "Git rename branch requires an exact listed local branch".into(),
    ))
}

pub async fn rename_listed_local_branch(
    workspace: &Workspace,
    from: &str,
    to: &str,
) -> AppResult<()> {
    rename_listed_local_branch_with_policy(
        workspace,
        from,
        to,
        crate::GitProcessPolicy::mutation(budget::MUTATION),
    )
    .await
}

pub(crate) async fn rename_listed_local_branch_with_policy(
    workspace: &Workspace,
    from: &str,
    to: &str,
    process_policy: crate::GitProcessPolicy,
) -> AppResult<()> {
    if !matches!(
        crate::workspace::repository_boundary(workspace).await?,
        crate::RepositoryBoundary::Exact
    ) {
        return Err(AppError::InvalidRequest(
            "Git rename branch requires a Project root that equals the repository top level".into(),
        ));
    }
    if crate::conflict::merge_in_progress(workspace).await?
        || crate::conflict::rebase_in_progress(workspace).await?
        || crate::conflict::cherry_pick_in_progress(workspace).await?
        || crate::conflict::revert_in_progress(workspace).await?
    {
        return Err(AppError::InvalidRequest(
            "Git rename branch cannot run during an in-progress merge, rebase, cherry-pick, or revert"
                .into(),
        ));
    }
    let unmerged =
        crate::workspace::run_git(workspace, &["ls-files", "--unmerged", "-z"], 1).await?;
    crate::ensure_success(&unmerged)?;
    if !unmerged.stdout.is_empty() || unmerged.stdout_truncated {
        return Err(AppError::InvalidRequest(
            "Git rename branch requires resolved conflicts".into(),
        ));
    }
    let listed = list_local_branches(workspace).await?;
    let (admitted_from, admitted_to) = admit_listed_local_branch_rename(&listed, from, to)?;
    let output = crate::cli::run_git_with_policy(
        workspace.root(),
        &["branch", "-m", "--", admitted_from, admitted_to],
        MAX_GIT_RENAME_BRANCH_OUTPUT_BYTES,
        process_policy,
    )
    .await?;
    crate::ensure_success(&output)?;
    Ok(())
}
