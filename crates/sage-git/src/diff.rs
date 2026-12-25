use std::{
    io::Read,
    path::{Path, PathBuf},
};

use sage_core::error::{AppError, AppResult};
use sage_core::win32_path::simplified;

pub use crate::diff_parse::MAX_DIFF_LINES;
use crate::{
    RepositoryBoundary,
    branch_diff_parse::{MAX_NAME_STATUS_BYTES, since_base},
    cli::run_git_user,
    diff_parse::{added_file_diff, parse_unified_diff},
    ensure_success,
    oid::admit_oid,
    repository_boundary, run_git,
    status::NumstatByPath,
    status_cache,
};
use sage_domain::{editor::FileDiff, repository::FileChange, resource::ResourceRef};
use sage_workspace::{Workspace, open_workspace_text_file};

pub(crate) const MAX_DIFF_BYTES: usize = 10 * 1024 * 1024;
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
const MAX_COUNTED_NEW_FILES: usize = 200;
const DEFAULT_CONTEXT_LINES: usize = 3;
const BINARY_SNIFF_BYTES: usize = 8_192;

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

fn read_untracked_diff_prefix(
    workspace: &Workspace,
    resource: &ResourceRef,
) -> AppResult<(String, bool, bool)> {
    let file = open_workspace_text_file(
        workspace.root(),
        workspace.root_identity(),
        &resource.relative_path,
        None,
    )?;
    let mut bytes = Vec::new();
    file.take(MAX_DIFF_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let truncated = bytes.len() > MAX_DIFF_BYTES;
    if truncated {
        bytes.truncate(MAX_DIFF_BYTES);
    }
    if bytes.iter().take(BINARY_SNIFF_BYTES).any(|&b| b == 0) {
        return Ok((String::new(), true, truncated));
    }
    let content = if truncated {
        // Trim any incomplete trailing UTF-8 sequence split at the byte cap.
        let mut end = bytes.len();
        while end > 0 && std::str::from_utf8(&bytes[..end]).is_err() && bytes.len() - end < 4 {
            end -= 1;
        }
        String::from_utf8_lossy(&bytes[..end]).into_owned()
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    Ok((content, false, truncated))
}

pub(crate) async fn untracked_line_counts(
    workspace: Workspace,
    changes: Vec<FileChange>,
) -> NumstatByPath {
    let count = move || {
        let mut bytes_left = MAX_DIFF_BYTES as u64;
        let untracked = changes.iter().filter(|c| c.worktree_status == "untracked");
        let lines_of = |change: &FileChange| {
            let path = &change.resource.relative_path;
            let size = std::fs::metadata(workspace.root().join(path)).ok()?.len();
            bytes_left = bytes_left.checked_sub(size)?;
            let (content, is_binary, _) =
                read_untracked_diff_prefix(&workspace, &change.resource).ok()?;
            let lines = content.lines().count() as u64;
            (!is_binary).then(|| (path.clone(), (Some(lines), Some(0))))
        };
        untracked
            .take(MAX_COUNTED_NEW_FILES)
            .filter_map(lines_of)
            .collect()
    };
    tokio::task::spawn_blocking(count).await.unwrap_or_default()
}

pub(crate) async fn path_before_rename(
    workspace: &Workspace,
    target: &str,
    path: &str,
) -> AppResult<Option<String>> {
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
    let fields = output.stdout.split(|byte| *byte == 0).collect::<Vec<_>>();
    let mut renames = fields.chunks_exact(3);
    let renamed = renames.find(|rename| rename[2] == path.as_bytes());
    Ok(renamed.map(|rename| String::from_utf8_lossy(rename[1]).into_owned()))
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
        let old_path = path_before_rename(workspace, &target, path).await?;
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
