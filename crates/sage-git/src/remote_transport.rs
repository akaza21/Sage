use sage_core::error::{AppError, AppResult};

use crate::process::credential_helpers as ch;
use crate::workspace::run_git;
use crate::{GitProcessPolicy, branches, budget, conflict, remotes};
use sage_workspace::Workspace;

const MAX_GIT_MUTATION_OUTPUT_BYTES: usize = 64 * 1024;

pub async fn fetch_listed_remote(ws: &Workspace, requested: &str) -> AppResult<()> {
    let p = GitProcessPolicy::remote_transport(budget::REMOTE);
    run_listed_remote(ws, requested, false, p).await
}

pub async fn push_listed_remote(ws: &Workspace, requested: &str) -> AppResult<()> {
    let p = GitProcessPolicy::remote_transport(budget::REMOTE);
    run_listed_remote(ws, requested, true, p).await
}

pub async fn sync_listed_remote(ws: &Workspace, requested: &str) -> AppResult<()> {
    fetch_listed_remote(ws, requested).await?;
    let status = crate::status(ws).await?;
    match (
        status.ahead > 0 || status.upstream.is_none(),
        status.behind > 0,
    ) {
        (true, true) => Err(AppError::InvalidRequest(format!(
            "Your branch and {requested} both have new commits. Merge or rebase in a terminal, then sync again."
        ))),
        (false, true) => crate::pull::pull_fast_forward(ws).await,
        (true, false) => push_listed_remote(ws, requested).await,
        (false, false) => Ok(()),
    }
}

#[cfg(test)]
pub(crate) async fn fetch_listed_remote_with_policy(
    ws: &Workspace,
    requested: &str,
    policy: GitProcessPolicy,
) -> AppResult<()> {
    run_listed_remote(ws, requested, false, policy).await
}

async fn run_listed_remote(
    ws: &Workspace,
    requested: &str,
    push: bool,
    policy: GitProcessPolicy,
) -> AppResult<()> {
    let act = if push { "Git push" } else { "Git fetch" };
    let adm = admit_idle_listed_remote(ws, requested, act).await?;
    let rs = if push {
        let b = current_listed_named_branch(ws, act).await?;
        format!("refs/heads/{b}:refs/heads/{b}")
    } else {
        String::new()
    };
    let args: &[&str] = if push {
        &["push", "-q", "-u", "--", &adm, &rs]
    } else {
        &["fetch", "-q", "--no-tags", "--", &adm]
    };
    let out =
        crate::cli::run_git_with_policy(ws.root(), args, MAX_GIT_MUTATION_OUTPUT_BYTES, policy)
            .await?;
    ensure_remote_transport_success(ws, Ok(&adm), push, &out).await
}

pub(crate) async fn ensure_remote_transport_success(
    ws: &Workspace,
    target: Result<&str, &str>,
    push: bool,
    out: &crate::cli::GitOutput,
) -> AppResult<()> {
    if out.status.success() {
        return Ok(());
    }
    if let Some(fail) = out.credential_discovery_failure
        && ch::is_auth_failure(&String::from_utf8_lossy(&out.stderr))
        && remote_uses_http(ws, target, push).await
    {
        return Err(AppError::GitCredentialHelper(fail));
    }
    Err(crate::cli::failure(out))
}

async fn remote_uses_http(ws: &Workspace, target: Result<&str, &str>, push: bool) -> bool {
    let owned;
    let name = match target {
        Ok(r) => r,
        Err(b) => {
            let k = format!("branch.{b}.remote");
            let Ok(o) = run_git(ws, &["config", "--local", "--get", &k], 512).await else {
                return false;
            };
            owned = String::from_utf8_lossy(&o.stdout).trim().to_owned();
            if !o.status.success() || owned.is_empty() {
                return false;
            }
            &owned
        }
    };
    let args: &[&str] = if push {
        &["remote", "get-url", "--push", "--", name]
    } else {
        &["remote", "get-url", "--", name]
    };
    matches!(run_git(ws, args, 2048).await, Ok(o) if o.status.success() && ch::is_http_url(&String::from_utf8_lossy(&o.stdout)))
}

pub(crate) async fn admit_idle_repository(ws: &Workspace, action: &str) -> AppResult<()> {
    if !matches!(
        crate::workspace::repository_boundary(ws).await?,
        crate::RepositoryBoundary::Exact
    ) {
        return Err(AppError::InvalidRequest(format!(
            "{action} requires a Project root that equals the repository top level"
        )));
    }
    if conflict::merge_in_progress(ws).await?
        || conflict::rebase_in_progress(ws).await?
        || conflict::cherry_pick_in_progress(ws).await?
        || conflict::revert_in_progress(ws).await?
    {
        return Err(AppError::InvalidRequest(format!(
            "{action} cannot run during an in-progress merge, rebase, cherry-pick, or revert"
        )));
    }
    Ok(())
}

async fn admit_idle_listed_remote(
    ws: &Workspace,
    requested: &str,
    action: &str,
) -> AppResult<String> {
    admit_idle_repository(ws, action).await?;
    let unmerged = run_git(ws, &["ls-files", "--unmerged", "-z"], 1).await?;
    crate::ensure_success(&unmerged)?;
    if !unmerged.stdout.is_empty() || unmerged.stdout_truncated {
        return Err(AppError::InvalidRequest(format!(
            "{action} requires resolved conflicts"
        )));
    }
    Ok(remotes::admit_listed_remote(&remotes::list_remotes(ws).await?, requested)?.to_owned())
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
