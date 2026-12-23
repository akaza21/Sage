use sage_core::error::{AppError, AppResult};

use crate::{
    branches::{LocalBranchList, MAX_BRANCH_NAME_BYTES, list_local_branches, valid_branch_name},
    budget,
};
use sage_workspace::Workspace;

const MAX_GIT_CREATE_BRANCH_OUTPUT_BYTES: usize = 64 * 1024;

pub(crate) fn admit_unlisted_local_branch_create<'a>(
    listed: &LocalBranchList,
    requested: &'a str,
) -> AppResult<&'a str> {
    if requested.is_empty()
        || requested.len() > MAX_BRANCH_NAME_BYTES
        || !valid_branch_name(requested)
    {
        return Err(AppError::InvalidRequest(
            "Git create branch identity exceeds its bounded contract".into(),
        ));
    }
    if listed.names.iter().any(|name| name == requested) {
        return Err(AppError::InvalidRequest(
            "Git create branch requires an unlisted local name".into(),
        ));
    }
    Ok(requested)
}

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
    let listed = list_local_branches(workspace).await?;
    let admitted = admit_unlisted_local_branch_create(&listed, requested)?;
    if listed.truncated {
        let ref_name = format!("refs/heads/{admitted}");
        let exists = crate::workspace::run_git(
            workspace,
            &["show-ref", "--verify", "--quiet", "--", &ref_name],
            1,
        )
        .await?;
        if exists.status.success() {
            return Err(AppError::InvalidRequest(
                "Git create branch requires an unlisted local name".into(),
            ));
        }
    }
    let mut args = vec!["branch", "--no-track", "--", admitted];
    if let Some(from) = from {
        if !listed.names.iter().any(|name| name == from) {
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
