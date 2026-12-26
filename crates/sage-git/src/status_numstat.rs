use std::{
    collections::{HashMap, HashSet},
    fs::File,
    path::Path,
};

use sage_core::error::{AppError, AppResult};
use sage_domain::{repository::FileChange, resource::ResourceRef};
use sage_workspace::Workspace;

use crate::{
    GitProcessPolicy, budget,
    parse::{NumstatByPath, merge_numstat},
    workspace::run_git_with_policy,
};

const MAX_STATUS_BYTES: usize = 4 * 1024 * 1024;
const MAX_NUMSTAT_PATH_ARG_BYTES: usize = 16 * 1024;
const NUMSTAT_BASE: [&str; 5] = ["diff", "--numstat", "-z", "--no-ext-diff", "--no-textconv"];

pub(crate) fn tracked_numstat_paths(changes: &[FileChange]) -> Vec<&str> {
    let mut paths = Vec::new();
    for change in changes {
        if change.worktree_status == "untracked" {
            continue;
        }
        paths.push(change.resource.relative_path.as_str());
        if let Some(original) = &change.original_resource {
            paths.push(original.relative_path.as_str());
        }
    }
    paths
}

pub(crate) fn is_unreadable(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|entry| {
        let is_other = !entry.is_file() && !entry.is_dir() && !entry.is_symlink();
        is_other || entry.is_file() && File::open(path).is_err()
    })
}

fn canonicalize_numstat_paths(
    workspace: &Workspace,
    stats: NumstatByPath,
) -> AppResult<NumstatByPath> {
    let mut canonical = HashMap::with_capacity(stats.len());
    for (relative_path, counts) in stats {
        let reported = ResourceRef {
            root_id: workspace.root_id().into(),
            relative_path,
        };
        let resource = workspace
            .git_resource_identity(&reported)
            .unwrap_or(reported);
        if canonical.insert(resource.relative_path, counts).is_some() {
            return Err(AppError::Git(
                "Git numstat returned duplicate canonical resource identities".into(),
            ));
        }
    }
    Ok(canonical)
}

async fn run_numstat_args(
    workspace: &Workspace,
    args: &[&str],
    stats: &mut NumstatByPath,
) -> AppResult<Option<bool>> {
    let policy = GitProcessPolicy::read(budget::READ);
    let output = run_git_with_policy(workspace, args, MAX_STATUS_BYTES, policy).await?;
    if !output.status.success() {
        return Ok(None);
    }
    Ok(Some(merge_numstat(
        stats,
        &output.stdout,
        output.stdout_truncated,
    )?))
}

/// `None` when Git refuses, as it does for all paths when it cannot read one of them.
pub(crate) async fn numstat_for_paths(
    workspace: &Workspace,
    base: &str,
    paths: &[&str],
) -> AppResult<Option<(NumstatByPath, bool)>> {
    if paths.is_empty() {
        return Ok(Some(Default::default()));
    }
    let total_bytes: usize = paths.iter().map(|path| path.len() + 1).sum();
    let mut stats = HashMap::new();
    let mut args = NUMSTAT_BASE.to_vec();
    let unfiltered = total_bytes > MAX_NUMSTAT_PATH_ARG_BYTES;
    if unfiltered {
        args.push(base);
    } else {
        args.extend([base, "--"]);
        args.extend_from_slice(paths);
    }
    let Some(truncated) = run_numstat_args(workspace, &args, &mut stats).await? else {
        return Ok(None);
    };
    let mut stats = canonicalize_numstat_paths(workspace, stats)?;
    if unfiltered {
        let wanted: HashSet<&str> = paths.iter().copied().collect();
        stats.retain(|path, _| wanted.contains(path.as_str()));
    }
    Ok(Some((stats, truncated)))
}
