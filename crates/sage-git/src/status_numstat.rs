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

pub(crate) async fn compute_numstat(
    workspace: &Workspace,
    diff_base: &str,
    key: (u64, u64, u64),
    changes: &[FileChange],
) -> AppResult<((NumstatByPath, NumstatByPath), bool)> {
    if changes.is_empty() {
        return Ok(Default::default());
    }
    if let Some(cached) = crate::status_cache::get_numstat(workspace.root(), key) {
        return Ok(cached);
    }
    let numstat_paths = tracked_numstat_paths(changes);
    let (new_files, numstat_res) = tokio::join!(
        crate::diff::untracked_line_counts(workspace.clone(), changes.to_vec()),
        numstat_for_paths(workspace, diff_base, &numstat_paths),
    );
    match numstat_res? {
        Some((stats, truncated)) => {
            let stats = (stats, new_files);
            crate::status_cache::put_numstat(workspace.root(), key, &stats, truncated);
            Ok((stats, truncated))
        }
        None => {
            let mut readable = numstat_paths;
            readable.retain(|path| !is_unreadable(&workspace.root().join(path)));
            let counted = numstat_for_paths(workspace, diff_base, &readable).await?;
            let (stats, truncated) = counted.unwrap_or_default();
            Ok(((stats, new_files), truncated))
        }
    }
}

async fn recent_commits_for_head(
    workspace: &Workspace,
    branch_oid: Option<&str>,
) -> AppResult<crate::history::RecentCommitList> {
    if branch_oid.is_none() {
        return Ok(crate::history::RecentCommitList {
            commits: Vec::new(),
            truncated: false,
        });
    }
    crate::history::list_recent_commits(workspace).await
}

async fn diff_base_for_head(workspace: &Workspace, branch_oid: Option<&str>) -> AppResult<String> {
    if branch_oid.is_some() {
        return Ok("HEAD".into());
    }
    crate::repository_diff_base(workspace.root()).await
}

async fn fetch_ref_metadata(
    workspace: &Workspace,
    work: &crate::status_coalesce::DeferredStatusWork,
) -> AppResult<crate::status_cache::CachedRefMetadata> {
    if let Some(cached) = crate::status_cache::get_ref_metadata(
        workspace.root(),
        work.ref_stamp,
        work.branch_oid.as_deref(),
        work.branch.as_deref(),
    ) {
        return Ok(cached);
    }
    let (branches, history, remotes, in_progress, diff_base) = tokio::try_join!(
        crate::branches::list_local_branches(workspace),
        recent_commits_for_head(workspace, work.branch_oid.as_deref()),
        crate::remotes::list_remotes(workspace),
        crate::in_progress::in_progress(workspace),
        diff_base_for_head(workspace, work.branch_oid.as_deref()),
    )?;
    let fresh = crate::status_cache::CachedRefMetadata {
        ref_stamp: work.ref_stamp,
        branch_oid: work.branch_oid.clone(),
        branch: work.branch.clone(),
        branches,
        history,
        remotes,
        in_progress,
        diff_base,
    };
    crate::status_cache::put_ref_metadata(workspace.root(), fresh.clone());
    Ok(fresh)
}

pub(crate) async fn complete_deferred_inner(
    workspace: &Workspace,
    work: &crate::status_coalesce::DeferredStatusWork,
) -> AppResult<crate::status_coalesce::StatusEnrichment> {
    use crate::status_coalesce::{NumstatEnrichment, RefMetadataEnrichment, StatusEnrichment};

    let numstat_key = (work.ref_stamp, work.status_hash, work.worktree_stat_hash);
    let known_base = work
        .cached_diff_base
        .as_deref()
        .or_else(|| work.branch_oid.as_ref().map(|_| "HEAD"));
    if work.needs_ref_metadata
        && work.needs_numstat
        && let Some(base) = known_base
    {
        let (meta, ((tracked, untracked), truncated)) = tokio::try_join!(
            fetch_ref_metadata(workspace, work),
            compute_numstat(workspace, base, numstat_key, &work.changes),
        )?;
        return Ok(StatusEnrichment {
            ref_metadata: Some(RefMetadataEnrichment {
                branches: meta.branches,
                history: meta.history,
                remotes: meta.remotes,
                in_progress: meta.in_progress,
            }),
            numstat: Some(NumstatEnrichment {
                tracked,
                untracked,
                truncated,
            }),
        });
    }
    let meta = if work.needs_ref_metadata {
        Some(fetch_ref_metadata(workspace, work).await?)
    } else {
        None
    };
    let numstat = if work.needs_numstat {
        let base = if let Some(base) = known_base {
            base.to_owned()
        } else if let Some(meta) = &meta {
            meta.diff_base.clone()
        } else {
            diff_base_for_head(workspace, work.branch_oid.as_deref()).await?
        };
        let ((tracked, untracked), truncated) =
            compute_numstat(workspace, &base, numstat_key, &work.changes).await?;
        Some(NumstatEnrichment {
            tracked,
            untracked,
            truncated,
        })
    } else {
        None
    };
    Ok(StatusEnrichment {
        ref_metadata: meta.map(|m| RefMetadataEnrichment {
            branches: m.branches,
            history: m.history,
            remotes: m.remotes,
            in_progress: m.in_progress,
        }),
        numstat,
    })
}
