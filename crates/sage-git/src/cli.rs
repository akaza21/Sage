use std::path::Path;

#[cfg(any(test, feature = "test-support"))]
use sage_core::error::RepositoryLayout;
use sage_core::error::{AppError, AppResult};

use crate::{budget, process};

pub(crate) use process::{GitOutput, GitProcessPolicy};

impl GitOutput {
    pub fn succeeded(&self) -> bool {
        self.status.success()
    }

    pub fn exit_code(&self) -> Option<i32> {
        self.status.code()
    }
}

pub enum RepositoryBoundary {
    Exact,
    Nested,
    NotRepository,
}

pub async fn repository_boundary(root: &Path) -> AppResult<RepositoryBoundary> {
    match process::exact_repository_boundary(root).await? {
        process::AdmittedBoundary::Exact => Ok(RepositoryBoundary::Exact),
        process::AdmittedBoundary::Nested => Ok(RepositoryBoundary::Nested),
        process::AdmittedBoundary::NotRepository => Ok(RepositoryBoundary::NotRepository),
        #[cfg(any(test, feature = "test-support"))]
        process::AdmittedBoundary::Fallback => {
            let output = match run_git(root, &["rev-parse", "--show-toplevel"], 32 * 1024).await {
                Err(AppError::RepositoryOutsideRoot(RepositoryLayout::NestedRoot)) => {
                    return Ok(RepositoryBoundary::Nested);
                }
                output => output?,
            };
            repository_boundary_from_output(root, &output)
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn repository_boundary_from_output(
    root: &Path,
    output: &GitOutput,
) -> AppResult<RepositoryBoundary> {
    if !output.status.success() {
        return Ok(RepositoryBoundary::NotRepository);
    }
    let top_level = std::str::from_utf8(&output.stdout)
        .map_err(|_| AppError::Git("Git top-level path is not valid UTF-8".into()))?
        .trim();
    if top_level.is_empty() {
        return Err(AppError::Git("Git returned an empty top-level path".into()));
    }
    let top_level = Path::new(top_level).canonicalize()?;
    if top_level == root {
        Ok(RepositoryBoundary::Exact)
    } else {
        Ok(RepositoryBoundary::Nested)
    }
}

pub async fn run_git(root: &Path, args: &[&str], stdout_limit: usize) -> AppResult<GitOutput> {
    match run_git_with_policy(
        root,
        args,
        stdout_limit,
        GitProcessPolicy::read(budget::READ),
    )
    .await
    {
        Err(AppError::GitEffectUnknown(message)) => Err(AppError::Git(message)),
        result => result,
    }
}

/// User-initiated read (e.g. file diff) that uses the reserved priority slots
/// ahead of background status/polling work.
pub(crate) async fn run_git_user(
    root: &Path,
    args: &[&str],
    stdout_limit: usize,
) -> AppResult<GitOutput> {
    match run_git_with_policy(
        root,
        args,
        stdout_limit,
        GitProcessPolicy::user_read(budget::READ),
    )
    .await
    {
        Err(AppError::GitEffectUnknown(message)) => Err(AppError::Git(message)),
        result => result,
    }
}

#[cfg_attr(
    not(feature = "test-support"),
    expect(unreachable_pub, reason = "re-exported for test support only")
)]
pub async fn run_git_with_policy(
    root: &Path,
    args: &[&str],
    stdout_limit: usize,
    policy: GitProcessPolicy,
) -> AppResult<GitOutput> {
    process::run(root, args, stdout_limit, policy).await
}

pub(crate) async fn run_git_with_authority(
    root: &Path,
    args: &[&str],
    stdout_limit: usize,
    policy: GitProcessPolicy,
    authority: process::GitRootAuthority,
) -> AppResult<GitOutput> {
    process::run_with_authority(root, args, stdout_limit, policy, authority).await
}

pub(crate) fn ensure_success(output: &GitOutput) -> AppResult<()> {
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    if let Some(lock) = stderr
        .split_once("Unable to create '")
        .and_then(|(_, rest)| rest.split_once("': File exists"))
        .map(|(lock, _)| lock)
        .filter(|lock| lock.ends_with(".lock"))
    {
        return Err(AppError::InvalidRequest(format!(
            "Another Git program is using this repository, or one stopped and left its lock behind. \
             Wait for it to finish and retry. If no Git program is running, delete {lock}"
        )));
    }
    Err(failure(output))
}

pub(crate) fn failure(output: &GitOutput) -> AppError {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut reason = stderr
        .lines()
        .filter(|line| !line.starts_with("warning: "))
        .collect::<Vec<_>>()
        .join("\n");
    if reason.trim().is_empty() {
        reason = stderr.into_owned();
    }
    AppError::Git(process::credential_helpers::scrub_credentials(
        reason.trim(),
    ))
}
