use sage_core::error::{AppError, AppResult};

use crate::{
    branches::{has_local_branch, valid_branch_name},
    budget,
};
use sage_workspace::Workspace;

const MAX_GIT_CREATE_BRANCH_OUTPUT_BYTES: usize = 64 * 1024;

pub async fn create_unlisted_local_branch(
    workspace: &Workspace,
    requested: &str,
    from: Option<&str>,
) -> AppResult<()> {
    create_unlisted_local_branch_with_policy(
        workspace,
        requested,
        from,
        crate::GitProcessPolicy::mutation(budget::MUTATION),
    )
    .await
}

pub(crate) async fn create_unlisted_local_branch_with_policy(
    workspace: &Workspace,
    requested: &str,
    from: Option<&str>,
    process_policy: crate::GitProcessPolicy,
) -> AppResult<()> {
    if !matches!(
        crate::workspace::repository_boundary(workspace).await?,
        crate::RepositoryBoundary::Exact
    ) {
        return Err(AppError::InvalidRequest(
            "Git create branch requires a Project root that equals the repository top level".into(),
        ));
    }
    if crate::conflict::merge_in_progress(workspace).await?
        || crate::conflict::rebase_in_progress(workspace).await?
        || crate::conflict::cherry_pick_in_progress(workspace).await?
        || crate::conflict::revert_in_progress(workspace).await?
    {
        return Err(AppError::InvalidRequest(
            "Git create branch cannot run during an in-progress merge, rebase, cherry-pick, or revert"
                .into(),
        ));
    }
    let unmerged =
        crate::workspace::run_git(workspace, &["ls-files", "--unmerged", "-z"], 1).await?;
    crate::ensure_success(&unmerged)?;
    if !unmerged.stdout.is_empty() || unmerged.stdout_truncated {
        return Err(AppError::InvalidRequest(
            "Git create branch requires resolved conflicts".into(),
        ));
    }
    if !valid_branch_name(requested) {
        return Err(AppError::InvalidRequest(
            "Git create branch identity exceeds its bounded contract".into(),
        ));
    }
    if has_local_branch(workspace, requested).await? {
        return Err(AppError::InvalidRequest(
            "Git create branch requires an unlisted local name".into(),
        ));
    }
    let mut args = vec!["branch", "--no-track", "--", requested];
    if let Some(from) = from {
        if !has_local_branch(workspace, from).await? {
            return Err(AppError::InvalidRequest(format!(
                "There is no branch “{from}” any more."
            )));
        }
        args.push(from);
    }
    let output = crate::cli::run_git_with_policy(
        workspace.root(),
        &args,
        MAX_GIT_CREATE_BRANCH_OUTPUT_BYTES,
        process_policy,
    )
    .await?;
    crate::ensure_success(&output)?;
    Ok(())
}
