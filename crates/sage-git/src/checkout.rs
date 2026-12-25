use sage_core::error::{AppError, AppResult};

use crate::{
    branches::{has_local_branch, named_branch},
    budget,
};
use sage_workspace::Workspace;

const MAX_GIT_CHECKOUT_OUTPUT_BYTES: usize = 64 * 1024;

pub async fn checkout_listed_local_branch(workspace: &Workspace, requested: &str) -> AppResult<()> {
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
            "Some files still have conflicts. Resolve them first, then switch the branch.".into(),
        ));
    }
    let status = crate::status(workspace).await?;
    if named_branch(status.branch.as_deref()) == Some(requested) {
        return Err(AppError::InvalidRequest(
            "Git checkout requires a different listed local branch".into(),
        ));
    }
    if !has_local_branch(workspace, requested).await? {
        return Err(AppError::InvalidRequest(
            "Git checkout requires an exact listed local branch".into(),
        ));
    }
    let args = ["switch", "--no-guess", "-q", "--", requested];
    switch(workspace, &args, requested).await
}

pub(crate) async fn switch(workspace: &Workspace, args: &[&str], onto: &str) -> AppResult<()> {
    let output = crate::cli::run_git_with_policy(
        workspace.root(),
        args,
        MAX_GIT_CHECKOUT_OUTPUT_BYTES,
        crate::GitProcessPolicy::mutation(budget::UNTIL_DONE),
    )
    .await?;
    if String::from_utf8_lossy(&output.stderr).contains("would be overwritten by checkout") {
        return Err(AppError::InvalidRequest(format!(
            "Your changes don't fit on “{onto}”. Commit or stash them, then switch"
        )));
    }
    crate::ensure_success(&output)
}
