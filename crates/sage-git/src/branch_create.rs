use sage_core::error::{AppError, AppResult};

use crate::{
    branches::{has_local_branch, valid_branch_name},
    checkout::switch,
    in_progress::{InProgress, in_progress},
};
use sage_workspace::Workspace;

/// One command, so that no branch is left behind when the changes don't fit on it.
pub async fn switch_to_new_branch(
    workspace: &Workspace,
    requested: &str,
    from: Option<&str>,
) -> AppResult<()> {
    if !matches!(
        crate::workspace::repository_boundary(workspace).await?,
        crate::RepositoryBoundary::Exact
    ) {
        return Err(AppError::InvalidRequest(
            "Git create branch requires a Project root that equals the repository top level".into(),
        ));
    }
    if in_progress(workspace).await? != InProgress::default() {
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
        return Err(AppError::InvalidRequest(format!(
            "“{requested}” can't be a branch name. Leave out spaces, “..” and signs such as ~ ^ : ? * [ \\"
        )));
    }
    if has_local_branch(workspace, requested).await? {
        return Err(AppError::InvalidRequest(format!(
            "There is already a branch “{requested}”"
        )));
    }
    let start = from.map(|from| format!("refs/heads/{from}"));
    let mut args = vec!["switch", "-q", "--no-track", "-c", requested];
    if let Some(from) = from
        && !has_local_branch(workspace, from).await?
    {
        return Err(AppError::InvalidRequest(format!(
            "There is no branch “{from}” any more."
        )));
    }
    args.extend(start.as_deref());
    let switched = switch(workspace, &args, from.unwrap_or(requested)).await;
    if matches!(
        switched,
        Err(AppError::Git(_) | AppError::InvalidRequest(_))
    ) && has_local_branch(workspace, requested).await?
    {
        return Err(AppError::InvalidRequest(format!(
            "The branch “{requested}” is there, but Git could not open it. Switch to it from the list"
        )));
    }
    switched
}
