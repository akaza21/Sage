use std::{collections::HashMap, time::Instant};

use sage_core::error::{AppError, AppResult};

use crate::{
    RepositoryBoundary,
    change_stamp::change_stamp,
    ensure_success,
    parse::{ParsedStatus, merge_numstat, parse_status},
    repository_boundary, repository_diff_base, run_git,
    status_cache::{self, CachedRefMetadata},
};
use sage_domain::{
    repository::{FileChange, ProjectRepositoryStatus, RootRepositoryStatus},
    resource::ResourceRef,
};
use sage_workspace::Workspace;

const MAX_STATUS_BYTES: usize = 4 * 1024 * 1024;
const MAX_NUMSTAT_PATH_ARG_BYTES: usize = 16 * 1024;
pub(crate) type NumstatCounts = (Option<u64>, Option<u64>);
pub(crate) type NumstatByPath = HashMap<String, NumstatCounts>;

pub async fn status(workspace: &Workspace) -> AppResult<RootRepositoryStatus> {
    status_inner(workspace, true).await
}

pub(crate) async fn status_without_index_refresh(
    workspace: &Workspace,
) -> AppResult<RootRepositoryStatus> {
    status_inner(workspace, false).await
}

async fn status_inner(
    workspace: &Workspace,
    allow_index_refresh: bool,
) -> AppResult<RootRepositoryStatus> {
    let started = Instant::now();
    let ref_stamp = status_cache::current_ref_stamp(workspace.root());
    if !status_cache::is_cached_exact_boundary(workspace.root(), ref_stamp) {
        match repository_boundary(workspace.root()).await? {
            RepositoryBoundary::Exact => {
                status_cache::record_exact_boundary(workspace.root(), ref_stamp);
            }
            RepositoryBoundary::Nested => {
                return Ok(RootRepositoryStatus::repository_subdirectory(
                    workspace.root_id(),
                    started.elapsed().as_millis() as u64,
                ));
            }
            RepositoryBoundary::NotRepository => {
                return Ok(RootRepositoryStatus::not_repository(
                    workspace.root_id(),
                    started.elapsed().as_millis() as u64,
                ));
            }
        }
    }
    let status_started = Instant::now();
    let status_output = run_git(
        workspace.root(),
        &[
            "status",
            "--branch",
            "--porcelain=v2",
            "-z",
            "--untracked-files=all",
        ],
        MAX_STATUS_BYTES,
    )
    .await?;
    ensure_success(&status_output)?;
    let status_elapsed = status_started.elapsed();
    let stamp = change_stamp(workspace.root());
    if allow_index_refresh {
        status_cache::maybe_refresh_index(workspace.root(), status_elapsed, stamp);
    }

    let status_hash = status_cache::hash_bytes(&status_output.stdout);
    let ParsedStatus {
        branch,
        branch_oid,
        upstream,
        ahead,
        behind,
        mut changes,
        truncated: parser_truncated,
        overflowed: changes_overflowed,
    } = parse_status(
        workspace.root_id(),
        &status_output.stdout,
        status_output.stdout_truncated,
    )?;
    for change in &mut changes {
        change.resource = workspace.git_resource_identity(&change.resource)?;
        if let Some(original) = &change.original_resource {
            change.original_resource = Some(workspace.git_resource_identity(original)?);
        }
    }
    let worktree_stat_hash =
        status_cache::enrich_blob_hashes_and_stat_key(workspace.root(), &mut changes);
    status_cache::record_status_baseline(
        workspace.root(),
        stamp,
        branch_oid.clone(),
        parser_truncated,
        &changes,
    );

    let metadata = if let Some(cached) = status_cache::get_ref_metadata(
        workspace.root(),
        ref_stamp,
        branch_oid.as_deref(),
        branch.as_deref(),
    ) {
        cached
    } else {
        let (listed, history, remotes, in_progress, diff_base) = tokio::try_join!(
            crate::branches::list_local_branches(workspace),
            recent_commits_for_head(workspace, branch_oid.as_deref()),
            crate::remotes::list_remotes(workspace),
            crate::in_progress::in_progress(workspace),
            diff_base_for_head(workspace, branch_oid.as_deref()),
        )?;
        let fresh = CachedRefMetadata {
            ref_stamp,
            branch_oid: branch_oid.clone(),
            branch: branch.clone(),
            branches: listed,
            history,
            remotes,
            in_progress,
            diff_base,
        };
        status_cache::put_ref_metadata(workspace.root(), fresh.clone());
        fresh
    };

    let numstat_paths = tracked_numstat_paths(&changes);
    let (stats, numstat_truncated) = if numstat_paths.is_empty() {
        (HashMap::new(), false)
    } else {
        let numstat_key = (ref_stamp, status_hash, worktree_stat_hash);
        if let Some(cached) = status_cache::get_numstat(workspace.root(), numstat_key) {
            cached
        } else {
            let computed =
                numstat_for_paths(workspace, &metadata.diff_base, &numstat_paths).await?;
            status_cache::put_numstat(workspace.root(), numstat_key, &computed.0, computed.1);
            computed
        }
    };
    for change in &mut changes {
        if let Some((additions, deletions)) = stats.get(&change.resource.relative_path) {
            change.additions = *additions;
            change.deletions = *deletions;
        }
    }
    let listed =
        crate::branches::compose_current_named_branch(metadata.branches, branch.as_deref());
    let has_named_branch = crate::branches::named_branch(branch.as_deref()).is_some();

    Ok(RootRepositoryStatus {
        root_id: workspace.root_id().into(),
        state: "repository".into(),
        branch,
        upstream: has_named_branch.then_some(upstream).flatten(),
        ahead: if has_named_branch { ahead } else { 0 },
        behind: if has_named_branch { behind } else { 0 },
        branches: listed.names,
        branches_truncated: listed.truncated,
        recent_commits: metadata.history.commits,
        recent_commits_truncated: metadata.history.truncated,
        remotes: metadata.remotes.names,
        remotes_truncated: metadata.remotes.truncated,
        merge_in_progress: metadata.in_progress.merge,
        rebase_in_progress: metadata.in_progress.rebase,
        cherry_pick_in_progress: metadata.in_progress.cherry_pick,
        revert_in_progress: metadata.in_progress.revert,
        changes,
        truncated: parser_truncated || numstat_truncated,
        changes_overflowed,
        elapsed_ms: started.elapsed().as_millis() as u64,
        message: None,
    })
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
    repository_diff_base(workspace.root()).await
}

fn tracked_numstat_paths(changes: &[FileChange]) -> Vec<&str> {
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

pub(crate) struct TrackingStatus {
    pub(crate) upstream: Option<String>,
    pub(crate) ahead: u64,
    pub(crate) behind: u64,
}

pub(crate) async fn tracking_status(
    workspace: &Workspace,
    branch: Option<&str>,
) -> AppResult<TrackingStatus> {
    if crate::branches::named_branch(branch).is_none() {
        return Ok(TrackingStatus {
            upstream: None,
            ahead: 0,
            behind: 0,
        });
    }
    let upstream = crate::workspace::run_git(
        workspace,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
        1024,
    )
    .await?;
    if !upstream.succeeded() && matches!(upstream.exit_code(), Some(1) | Some(128)) {
        return Ok(TrackingStatus {
            upstream: None,
            ahead: 0,
            behind: 0,
        });
    }
    ensure_success(&upstream)?;
    if upstream.stdout_truncated {
        return Err(AppError::ResourceLimit(
            "Git upstream identity exceeds its bounded contract".into(),
        ));
    }
    let upstream = std::str::from_utf8(&upstream.stdout)
        .map_err(|_| AppError::Git("Git returned a non-UTF-8 upstream identity".into()))?
        .trim();
    if upstream.is_empty() || upstream.len() > 512 || upstream.chars().any(char::is_control) {
        return Err(AppError::Git(
            "Git returned an invalid upstream identity".into(),
        ));
    }
    let counts = crate::workspace::run_git(
        workspace,
        &["rev-list", "--left-right", "--count", "@{upstream}...HEAD"],
        128,
    )
    .await?;
    ensure_success(&counts)?;
    if counts.stdout_truncated {
        return Err(AppError::ResourceLimit(
            "Git tracking counts exceed their bounded contract".into(),
        ));
    }
    let counts = std::str::from_utf8(&counts.stdout)
        .map_err(|_| AppError::Git("Git returned non-UTF-8 tracking counts".into()))?
        .split_whitespace()
        .map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| AppError::Git("Git returned invalid tracking counts".into()))?;
    let [behind, ahead] = counts.as_slice() else {
        return Err(AppError::Git(
            "Git returned incomplete tracking counts".into(),
        ));
    };
    Ok(TrackingStatus {
        upstream: Some(upstream.into()),
        ahead: *ahead,
        behind: *behind,
    })
}

pub(crate) fn canonicalize_numstat_paths(
    workspace: &Workspace,
    stats: NumstatByPath,
) -> AppResult<NumstatByPath> {
    let mut canonical = HashMap::with_capacity(stats.len());
    for (relative_path, counts) in stats {
        let resource = workspace.git_resource_identity(&ResourceRef {
            root_id: workspace.root_id().into(),
            relative_path,
        })?;
        if canonical.insert(resource.relative_path, counts).is_some() {
            return Err(AppError::Git(
                "Git numstat returned duplicate canonical resource identities".into(),
            ));
        }
    }
    Ok(canonical)
}

pub async fn project_status(
    roots: Vec<(String, Result<Workspace, String>)>,
) -> ProjectRepositoryStatus {
    let started = Instant::now();
    let mut results = vec![None; roots.len()];
    let mut tasks = Vec::with_capacity(roots.len());
    for (index, (root_id, workspace)) in roots.into_iter().enumerate() {
        match workspace {
            Ok(workspace) => tasks.push((
                index,
                root_id,
                tokio::spawn(async move { status(&workspace).await }),
            )),
            Err(message) => {
                results[index] = Some(RootRepositoryStatus::unavailable(root_id, message))
            }
        }
    }
    for (index, root_id, task) in tasks {
        results[index] = Some(match task.await {
            Ok(Ok(status)) => status,
            Ok(Err(error)) => RootRepositoryStatus::unavailable(root_id, error.to_string()),
            Err(error) => RootRepositoryStatus::unavailable(
                root_id,
                format!("Git status task failed: {error}"),
            ),
        });
    }
    let roots = results.into_iter().flatten().collect::<Vec<_>>();
    ProjectRepositoryStatus {
        truncated: roots.iter().any(|root| root.truncated),
        roots,
        elapsed_ms: started.elapsed().as_millis() as u64,
    }
}

async fn numstat_for_paths(
    workspace: &Workspace,
    base: &str,
    paths: &[&str],
) -> AppResult<(NumstatByPath, bool)> {
    if paths.is_empty() {
        return Ok((HashMap::new(), false));
    }
    let total_bytes: usize = paths.iter().map(|path| path.len() + 1).sum();
    let mut args = vec![
        "diff",
        "--numstat",
        "-z",
        "--no-ext-diff",
        "--no-textconv",
        base,
    ];
    if total_bytes <= MAX_NUMSTAT_PATH_ARG_BYTES {
        args.push("--");
        args.extend_from_slice(paths);
    }
    let output = run_git(workspace.root(), &args, MAX_STATUS_BYTES).await?;
    ensure_success(&output)?;
    let mut stats = HashMap::new();
    let truncated = merge_numstat(&mut stats, &output.stdout, output.stdout_truncated)?;
    Ok((canonicalize_numstat_paths(workspace, stats)?, truncated))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unchanged_status_refresh_spawns_at_most_one_git_process() {
        let root =
            std::env::temp_dir().join(format!("sage-status-budget-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let output = crate::process::fixture_git()
                .arg("-C")
                .arg(&root)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "sage@example.invalid"]);
        git(&["config", "user.name", "Sage Test"]);
        git(&["config", "core.autocrlf", "false"]);
        std::fs::write(root.join("tracked.txt"), "before\n").unwrap();
        git(&["add", "tracked.txt"]);
        git(&["commit", "-qm", "initial"]);
        std::fs::write(root.join("tracked.txt"), "after\n").unwrap();

        let workspace = Workspace::open("project-test", "root-test", &root).unwrap();
        let counts = crate::process::GitCommandCounts::observe(&root);

        let first = status(&workspace).await.unwrap();
        assert_eq!(first.changes.len(), 1);
        assert_eq!(first.changes[0].additions, Some(1));
        assert_eq!(first.changes[0].deletions, Some(1));
        assert!(first.changes[0].blob_hash.is_some());

        // Guardrail 3: an unchanged refresh spawns <= 1 Git process (only `status`).
        counts.reset();
        let second = status(&workspace).await.unwrap();
        assert_eq!(second.changes.len(), 1);
        assert_eq!(second.changes[0].additions, Some(1));
        assert_eq!(second.changes[0].deletions, Some(1));
        assert_eq!(second.branches, first.branches);
        assert_eq!(second.recent_commits, first.recent_commits);
        assert_eq!(counts.count("status"), 1);
        assert!(counts.count("update-index") <= 1);
        assert_eq!(
            counts.total() - counts.count("update-index"),
            1,
            "unchanged status refresh must spawn <= 1 foreground git process"
        );

        // Editing the tracked file re-runs only `status` + path-limited `diff`,
        // still skipping branches, log, remotes, in-progress, and boundary probes.
        counts.reset();
        std::fs::write(root.join("tracked.txt"), "after\nsecond line\n").unwrap();
        let third = status(&workspace).await.unwrap();
        assert_eq!(third.changes[0].additions, Some(2));
        assert_eq!(counts.count("status"), 1);
        assert_eq!(counts.count("diff"), 1);
        assert!(counts.count("update-index") <= 1);
        assert_eq!(counts.total() - counts.count("update-index"), 2);

        drop(counts);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn status_keeps_working_with_non_utf8_tracked_and_untracked_paths() {
        use super::*;
        use std::{ffi::OsStr, fs, os::unix::ffi::OsStrExt};

        let root = std::env::temp_dir().join(format!("sage-status-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let output = crate::process::fixture_git()
                .arg("-C")
                .arg(&root)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-q", "-b", "main"]);
        let tracked = root.join(OsStr::from_bytes(b"tracked-\xff.txt"));
        fs::write(&tracked, "before\n").unwrap();
        fs::write(root.join("ordinary.txt"), "before\n").unwrap();
        git(&["add", "."]);
        git(&[
            "-c",
            "user.name=Sage Test",
            "-c",
            "user.email=test",
            "commit",
            "-qm",
            "initial",
        ]);
        fs::write(&tracked, "after\n").unwrap();
        fs::write(root.join(OsStr::from_bytes(b"untracked-\xff.txt")), "new\n").unwrap();
        fs::write(root.join("ordinary.txt"), "after\n").unwrap();
        let workspace = Workspace::open("project-test", "root-test", &root).unwrap();
        let result = status(&workspace).await;
        fs::remove_dir_all(&root).unwrap();
        let result = result.unwrap();
        assert_eq!(result.state, "repository");
        assert_eq!(result.branch.as_deref(), Some("main"));
        assert_eq!(result.recent_commits.len(), 1);
        assert_eq!(result.changes.len(), 1);
        assert_eq!(result.changes[0].resource.relative_path, "ordinary.txt");
        assert_eq!(result.changes[0].worktree_status, "modified");
        assert_eq!(result.changes[0].additions, Some(1));
        assert_eq!(result.changes[0].deletions, Some(1));
        assert!(!result.truncated);
        assert!(!result.changes_overflowed);
    }
}
