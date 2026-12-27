use std::path::{Path, PathBuf};

use sage_core::error::{AppError, AppResult};
use sage_core::win32_path::simplified;

pub use crate::diff_parse::MAX_DIFF_LINES;
pub(crate) use crate::diff_parse::{MAX_DIFF_BYTES, untracked_line_counts};
use crate::{
    RepositoryBoundary,
    branch_diff_parse::{MAX_NAME_STATUS_BYTES, parse_renames, since_base},
    cli::run_git_user,
    diff_parse::{
        added_file_diff, exceeds_whole_diff_budget, parse_unified_diff, read_untracked_diff_prefix,
    },
    ensure_success,
    oid::admit_oid,
    repository_boundary, run_git, status_cache,
};
use sage_domain::{editor::FileDiff, resource::ResourceRef};
use sage_workspace::Workspace;

pub(crate) const ONE_COMMIT: [&str; 8] = [
    "-m",
    "--first-parent",
    "--root",
    "--no-show-signature",
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "--format=",
];
const FILES_DIFFER: i32 = 1;
const DEFAULT_CONTEXT_LINES: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitDiffScope {
    Staged,
    Unstaged,
    Commit(String),
    File(PathBuf),
    SinceBase { base: String, head: String },
}

enum RawDiff {
    Untracked {
        resource: ResourceRef,
        content: String,
        binary: bool,
        truncated: bool,
    },
    Unified {
        resource: ResourceRef,
        stdout: Vec<u8>,
        truncated: bool,
    },
}

pub(crate) async fn path_before_rename(
    workspace: &Workspace,
    target: &str,
    path: &str,
) -> AppResult<Option<String>> {
    Ok(read_target_renames(workspace, target).await?.0.remove(path))
}

async fn path_before_rename_for_target(
    workspace: &Workspace,
    ref_stamp: u64,
    target: &str,
    path: &str,
) -> AppResult<Option<String>> {
    if let Some((complete, renames)) =
        status_cache::get_branch_renames(workspace.root(), ref_stamp, target)
        && (renames.contains_key(path) || complete)
    {
        return Ok(renames.get(path).cloned());
    }
    let (renames, complete) = read_target_renames(workspace, target).await?;
    let found = renames.get(path).cloned();
    status_cache::put_branch_renames(
        workspace.root(),
        ref_stamp,
        target.to_owned(),
        complete,
        renames,
    );
    Ok(found)
}

async fn read_target_renames(
    workspace: &Workspace,
    target: &str,
) -> AppResult<(std::collections::HashMap<String, String>, bool)> {
    let args = [
        "diff",
        "--name-status",
        "--diff-filter=R",
        "-z",
        target,
        "--",
    ];
    let output = run_git_user(workspace.root(), &args, MAX_NAME_STATUS_BYTES).await?;
    ensure_success(&output)?;
    Ok((
        parse_renames(&output.stdout, output.stdout_truncated),
        !output.stdout_truncated,
    ))
}

async fn load_raw_diff(
    workspace: &Workspace,
    resource: &ResourceRef,
    scope: Option<&GitDiffScope>,
    context_lines: usize,
) -> AppResult<RawDiff> {
    let context = format!("--unified={context_lines}");
    if let Some(GitDiffScope::File(original)) = scope {
        let path = workspace.validate_resource(resource, false)?;
        let original = simplified(original);
        let original = original.to_str().ok_or_else(|| {
            AppError::InvalidRequest("the name of the other file can't be read".into())
        })?;
        let mut args = vec!["diff", "--no-index", "--no-ext-diff", "--no-textconv"];
        args.extend(["--no-color", &context, "--", original, &path]);
        let output = run_git_user(workspace.root(), &args, MAX_DIFF_BYTES).await?;
        if output.status.code() != Some(FILES_DIFFER) || output.stdout.is_empty() {
            ensure_success(&output)?;
        }
        return Ok(RawDiff::Unified {
            resource: resource.clone(),
            stdout: output.stdout,
            truncated: output.stdout_truncated,
        });
    }
    let ref_stamp = status_cache::current_ref_stamp(workspace.root()).await;
    if !matches!(
        repository_boundary(workspace.root()).await?,
        RepositoryBoundary::Exact
    ) {
        return Err(AppError::InvalidRequest(
            "diffs require a selected root that equals the Git top level".into(),
        ));
    }
    if let Some(GitDiffScope::Commit(oid)) = scope {
        admit_oid(oid)?;
        let mut args = vec!["log", "--max-count=1", "--follow", "--patch", &context];
        args.extend(ONE_COMMIT);
        args.extend([oid, "--", &resource.relative_path]);
        let output = run_git_user(workspace.root(), &args, MAX_DIFF_BYTES).await?;
        ensure_success(&output)?;
        return Ok(RawDiff::Unified {
            resource: resource.clone(),
            stdout: output.stdout,
            truncated: output.stdout_truncated,
        });
    }
    if let Some(GitDiffScope::SinceBase { base, head }) = scope {
        let path = resource.relative_path.as_str();
        let target = since_base(base, head)?;
        let old_path = path_before_rename_for_target(workspace, ref_stamp, &target, path).await?;
        let mut args = vec!["diff", "--no-ext-diff", "--no-textconv", "--no-color"];
        args.extend([&context, &target, "--", path]);
        args.extend(old_path.as_deref());
        let output = run_git_user(workspace.root(), &args, MAX_DIFF_BYTES).await?;
        ensure_success(&output)?;
        return Ok(RawDiff::Unified {
            resource: resource.clone(),
            stdout: output.stdout,
            truncated: output.stdout_truncated,
        });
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
    let is_staged = matches!(scope, Some(GitDiffScope::Staged));
    let diff_from = async |base: Option<&str>| {
        let mut args = vec!["diff", "--no-ext-diff", "--no-textconv", "--no-color"];
        args.push(&context);
        args.extend(is_staged.then_some("--cached"));
        args.extend(base);
        args.extend(["--", relative_path.as_str()]);
        let output = run_git_user(workspace.root(), &args, MAX_DIFF_BYTES).await?;
        ensure_success(&output)?;
        AppResult::Ok(output)
    };
    let mut output = diff_from(base.as_deref()).await?;

    if !is_staged
        && (output.stdout.is_empty() || is_deletion(&output.stdout))
        && is_untracked(workspace.root(), relative_path).await?
    {
        if let Some(base) = base.filter(|_| !output.stdout.is_empty()) {
            let committed = format!("{base}:{relative_path}");
            output = diff_from(Some(&committed)).await?;
            return Ok(RawDiff::Unified {
                resource,
                stdout: output.stdout,
                truncated: output.stdout_truncated,
            });
        }
        let (content, binary, truncated) = read_untracked_diff_prefix(workspace, &resource)?;
        return Ok(RawDiff::Untracked {
            resource,
            content,
            binary,
            truncated,
        });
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
    diff_with_context(workspace, resource, scope.as_ref(), DEFAULT_CONTEXT_LINES).await
}

/// One hunk with every line of the file, or the usual hunks when the file is too long for that.
pub async fn whole_file_diff(
    workspace: &Workspace,
    resource: &ResourceRef,
    scope: Option<GitDiffScope>,
) -> AppResult<FileDiff> {
    if matches!(
        scope,
        None | Some(GitDiffScope::Unstaged | GitDiffScope::File(_))
    ) && exceeds_whole_diff_budget(workspace, resource).await
    {
        return scoped_file_diff(workspace, resource, scope).await;
    }
    let whole = diff_with_context(workspace, resource, scope.as_ref(), MAX_DIFF_LINES).await?;
    if whole.truncated {
        return scoped_file_diff(workspace, resource, scope).await;
    }
    Ok(whole)
}

async fn diff_with_context(
    workspace: &Workspace,
    resource: &ResourceRef,
    scope: Option<&GitDiffScope>,
    context_lines: usize,
) -> AppResult<FileDiff> {
    match load_raw_diff(workspace, resource, scope, context_lines).await? {
        RawDiff::Untracked {
            resource,
            content,
            binary,
            truncated,
        } => {
            if binary {
                return Ok(FileDiff {
                    resource,
                    hunks: Vec::new(),
                    binary: true,
                    truncated: false,
                });
            }
            let truncated = truncated || content.lines().nth(MAX_DIFF_LINES).is_some();
            Ok(added_file_diff(resource, &content, truncated))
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

fn is_deletion(diff: &[u8]) -> bool {
    let mut header = diff.split(|byte| *byte == b'\n').skip(1);
    header
        .next()
        .is_some_and(|line| line.starts_with(b"deleted file mode"))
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
    let mut records = output.stdout.split(|byte| *byte == 0);
    Ok(records.any(|record| record.strip_prefix(b"? ") == Some(relative_path.as_bytes())))
}
