//! Branch and change count for each repository of a folder-of-repositories
//! list. One porcelain status per repository through the bounded Git runner,
//! with at most `MAX_CONCURRENT_SUMMARIES` in flight.

use sage_core::error::AppResult;
use sage_domain::repository::{RepositoryRef, RepositorySummary};
use sage_workspace::Workspace;
use tokio::task::JoinSet;

use crate::{
    RepositoryBoundary, ensure_success, parse::parse_status, repository_boundary, run_git,
};

pub const MAX_CONCURRENT_SUMMARIES: usize = 4;
const MAX_SUMMARY_STATUS_BYTES: usize = 4 * 1024 * 1024;

/// Summaries in input order. A repository whose workspace could not open or
/// whose status failed is listed as `unavailable` with the reason.
pub async fn summaries(
    repositories: Vec<(RepositoryRef, AppResult<Workspace>)>,
) -> Vec<RepositorySummary> {
    let mut results: Vec<Option<RepositorySummary>> = vec![None; repositories.len()];
    let mut pending = repositories.into_iter().enumerate();
    let mut running = JoinSet::new();
    loop {
        while running.len() < MAX_CONCURRENT_SUMMARIES {
            let Some((index, (repository, workspace))) = pending.next() else {
                break;
            };
            match workspace {
                Ok(workspace) => {
                    running.spawn(async move {
                        let summary = match summary(&repository, &workspace).await {
                            Ok(summary) => summary,
                            Err(error) => unavailable(repository, error.public_message()),
                        };
                        (index, summary)
                    });
                }
                Err(error) => {
                    results[index] = Some(unavailable(repository, error.public_message()))
                }
            }
        }
        let Some(joined) = running.join_next().await else {
            break;
        };
        if let Ok((index, summary)) = joined {
            results[index] = Some(summary);
        }
    }
    results.into_iter().flatten().collect()
}

async fn summary(
    repository: &RepositoryRef,
    workspace: &Workspace,
) -> AppResult<RepositorySummary> {
    if !matches!(
        repository_boundary(workspace.root()).await?,
        RepositoryBoundary::Exact
    ) {
        return Ok(unavailable(
            repository.clone(),
            "This folder is not a Git repository. If it holds repositories, open one of them as a folder.".into(),
        ));
    }
    let output = run_git(
        workspace.root(),
        &[
            "status",
            "--branch",
            "--porcelain=v2",
            "-z",
            "--untracked-files=all",
        ],
        MAX_SUMMARY_STATUS_BYTES,
    )
    .await?;
    ensure_success(&output)?;
    let parsed = parse_status(workspace.root_id(), &output.stdout, output.stdout_truncated)?;
    Ok(RepositorySummary {
        r#ref: repository.clone(),
        state: "repository".into(),
        branch: parsed.branch,
        change_count: parsed.changes.len() as u64,
        changes_overflowed: parsed.overflowed || parsed.truncated,
        message: None,
    })
}

fn unavailable(repository: RepositoryRef, message: String) -> RepositorySummary {
    RepositorySummary {
        r#ref: repository,
        state: "unavailable".into(),
        branch: None,
        change_count: 0,
        changes_overflowed: false,
        message: Some(message),
    }
}
