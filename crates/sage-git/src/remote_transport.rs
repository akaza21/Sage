use sage_core::error::{AppError, AppResult};

use crate::{GitProcessPolicy, branches, budget, conflict, remotes};
use sage_workspace::Workspace;

const MAX_GIT_MUTATION_OUTPUT_BYTES: usize = 64 * 1024;

pub async fn fetch_listed_remote(workspace: &Workspace, requested: &str) -> AppResult<()> {
    let policy = GitProcessPolicy::remote_transport(budget::REMOTE);
    fetch_listed_remote_with_policy(workspace, requested, policy).await
}

pub async fn push_listed_remote(workspace: &Workspace, requested: &str) -> AppResult<()> {
    let policy = GitProcessPolicy::remote_transport(budget::REMOTE);
    push_listed_remote_with_policy(workspace, requested, policy).await
}

pub(crate) async fn fetch_listed_remote_with_policy(
    workspace: &Workspace,
    requested: &str,
    process_policy: crate::GitProcessPolicy,
) -> AppResult<()> {
    let admitted = admit_idle_listed_remote(workspace, requested, "Git fetch").await?;
    let output = crate::cli::run_git_with_policy(
        workspace.root(),
        &["fetch", "-q", "--no-tags", "--", &admitted],
        MAX_GIT_MUTATION_OUTPUT_BYTES,
        process_policy,
    )
    .await?;
    crate::ensure_success(&output)
}

pub(crate) async fn push_listed_remote_with_policy(
    workspace: &Workspace,
    requested: &str,
    process_policy: crate::GitProcessPolicy,
) -> AppResult<()> {
    let admitted = admit_idle_listed_remote(workspace, requested, "Git push").await?;
    let branch = current_listed_named_branch(workspace, "Git push").await?;
    let refspec = exact_branch_refspec(&branch);
    let output = crate::cli::run_git_with_policy(
        workspace.root(),
        &["push", "-q", "-u", "--", &admitted, &refspec],
        MAX_GIT_MUTATION_OUTPUT_BYTES,
        process_policy,
    )
    .await?;
    crate::ensure_success(&output)
}

fn exact_branch_refspec(branch: &str) -> String {
    format!("refs/heads/{branch}:refs/heads/{branch}")
}

pub(crate) async fn admit_idle_repository(workspace: &Workspace, action: &str) -> AppResult<()> {
    if !matches!(
        crate::workspace::repository_boundary(workspace).await?,
        crate::RepositoryBoundary::Exact
    ) {
        return Err(AppError::InvalidRequest(format!(
            "{action} requires a Project root that equals the repository top level"
        )));
    }
    if conflict::merge_in_progress(workspace).await?
        || conflict::rebase_in_progress(workspace).await?
        || conflict::cherry_pick_in_progress(workspace).await?
        || conflict::revert_in_progress(workspace).await?
    {
        return Err(AppError::InvalidRequest(format!(
            "{action} cannot run during an in-progress merge, rebase, cherry-pick, or revert"
        )));
    }
    Ok(())
}

async fn admit_idle_listed_remote(
    workspace: &Workspace,
    requested: &str,
    action: &str,
) -> AppResult<String> {
    admit_idle_repository(workspace, action).await?;
    let unmerged =
        crate::workspace::run_git(workspace, &["ls-files", "--unmerged", "-z"], 1).await?;
    crate::ensure_success(&unmerged)?;
    if !unmerged.stdout.is_empty() || unmerged.stdout_truncated {
        return Err(AppError::InvalidRequest(format!(
            "{action} requires resolved conflicts"
        )));
    }
    let listed = remotes::list_remotes(workspace).await?;
    Ok(remotes::admit_listed_remote(&listed, requested)?.to_owned())
}

async fn current_listed_named_branch(workspace: &Workspace, action: &str) -> AppResult<String> {
    let status = crate::status(workspace).await?;
    let current = branches::named_branch(status.branch.as_deref()).ok_or_else(|| {
        AppError::InvalidRequest(format!("{action} requires a current named branch"))
    })?;
    let listed = branches::list_local_branches(workspace).await?;
    listed
        .names
        .iter()
        .find(|name| name.as_str() == current)
        .cloned()
        .ok_or_else(|| {
            AppError::InvalidRequest(format!("{action} requires a current listed local branch"))
        })
}
