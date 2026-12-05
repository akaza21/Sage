use std::path::Path;

use sage_core::error::{AppError, AppResult};

pub use crate::diff_parse::MAX_DIFF_LINES;
use crate::{
    RepositoryBoundary,
    cli::run_git_user,
    diff_parse::{added_file_diff, parse_unified_diff},
    ensure_success, repository_boundary, run_git, status_cache,
};
use sage_domain::{
    editor::{FileDiff, TextFile},
    resource::ResourceRef,
};
use sage_workspace::Workspace;

const MAX_DIFF_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitDiffScope {
    Staged,
    Unstaged,
}

enum RawDiff {
    Untracked {
        resource: ResourceRef,
        document: TextFile,
    },
    Unified {
        resource: ResourceRef,
        stdout: Vec<u8>,
        truncated: bool,
    },
}

async fn load_raw_diff(
    workspace: &Workspace,
    resource: &ResourceRef,
    scope: Option<GitDiffScope>,
) -> AppResult<RawDiff> {
    let ref_stamp = status_cache::current_ref_stamp(workspace.root());
    if !status_cache::is_cached_exact_boundary(workspace.root(), ref_stamp)
        && !matches!(
            repository_boundary(workspace.root()).await?,
            RepositoryBoundary::Exact
        )
    {
        return Err(AppError::InvalidRequest(
            "diffs require a selected root that equals the Git top level".into(),
        ));
    }
    let admitted = workspace.git_resource_identity(resource)?;
    if admitted.relative_path != resource.relative_path {
        return Err(AppError::InvalidRequest(
            "resource path is not the canonical root-relative identity".into(),
        ));
    }
    let resource = admitted;
    let relative_path = &resource.relative_path;
    let base = if matches!(scope, Some(GitDiffScope::Unstaged)) {
        None
    } else if let Some(cached) = status_cache::cached_diff_base(workspace.root(), ref_stamp) {
        Some(cached)
    } else {
        Some(repository_diff_base_with(workspace.root(), true).await?)
    };
    let mut args = vec![
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--unified=3",
    ];
    if matches!(scope, Some(GitDiffScope::Staged)) {
        args.push("--cached");
    }
    if let Some(base) = &base {
        args.push(base);
    }
    args.extend(["--", relative_path.as_str()]);
    let output = run_git_user(workspace.root(), &args, MAX_DIFF_BYTES).await?;
    ensure_success(&output)?;

    if !matches!(scope, Some(GitDiffScope::Staged))
        && output.stdout.is_empty()
        && is_untracked(workspace.root(), relative_path).await?
    {
        let document = workspace.read_text_file(&resource)?;
        return Ok(RawDiff::Untracked { resource, document });
    }

    Ok(RawDiff::Unified {
        resource,
        stdout: output.stdout,
        truncated: output.stdout_truncated,
    })
}

pub async fn file_diff(workspace: &Workspace, resource: &ResourceRef) -> AppResult<FileDiff> {
    scoped_file_diff(workspace, resource, None).await
}

pub async fn scoped_file_diff(
    workspace: &Workspace,
    resource: &ResourceRef,
    scope: Option<GitDiffScope>,
) -> AppResult<FileDiff> {
    match load_raw_diff(workspace, resource, scope).await? {
        RawDiff::Untracked { resource, document } => {
            let truncated = document.content.lines().nth(MAX_DIFF_LINES).is_some();
            Ok(added_file_diff(resource, &document.content, truncated))
        }
        RawDiff::Unified {
            resource,
            stdout,
            truncated,
        } => parse_unified_diff(&resource, &String::from_utf8_lossy(&stdout), truncated),
    }
}

#[cfg(test)]
mod tests;

pub(crate) async fn repository_diff_base(root: &Path) -> AppResult<String> {
    repository_diff_base_with(root, false).await
}

pub(crate) async fn repository_diff_base_with(
    root: &Path,
    user_priority: bool,
) -> AppResult<String> {
    let head = if user_priority {
        run_git_user(root, &["rev-parse", "--verify", "--quiet", "HEAD"], 256).await?
    } else {
        run_git(root, &["rev-parse", "--verify", "--quiet", "HEAD"], 256).await?
    };
    if head.status.success() {
        return Ok("HEAD".into());
    }

    let empty_tree = if user_priority {
        run_git_user(root, &["hash-object", "-t", "tree", "--stdin"], 256).await?
    } else {
        run_git(root, &["hash-object", "-t", "tree", "--stdin"], 256).await?
    };
    ensure_success(&empty_tree)?;
    let oid = std::str::from_utf8(&empty_tree.stdout)
        .map_err(|_| AppError::Git("Git returned a non-UTF-8 object id".into()))?
        .trim();
    if oid.is_empty() {
        return Err(AppError::Git("Git returned an empty tree object id".into()));
    }
    Ok(oid.into())
}

async fn is_untracked(root: &Path, relative_path: &str) -> AppResult<bool> {
    let output = run_git_user(
        root,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--untracked-files=all",
            "--",
            relative_path,
        ],
        4 * 1024,
    )
    .await?;
    ensure_success(&output)?;
    Ok(output.stdout.starts_with(b"? "))
}
