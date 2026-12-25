use std::{collections::HashMap, fs::File, path::Path, time::Instant};

use sage_core::error::{AppError, AppResult};

use crate::{
    RepositoryBoundary,
    change_stamp::change_stamp,
    diff::untracked_line_counts,
    ensure_success,
    parse::{MAX_CHANGES, ParsedStatus, is_conflicted, merge_numstat, parse_status},
    repository_boundary, repository_diff_base, run_git,
    status_cache::{self, CachedRefMetadata},
};
use sage_domain::{
    repository::{FileChange, ProjectRepositoryStatus, RootRepositoryStatus},
    resource::ResourceRef,
};
use sage_workspace::Workspace;

pub(crate) const STATUS_ARGUMENTS: [&str; 5] = [
    "status",
    "--branch",
    "--porcelain=v2",
    "-z",
    "--untracked-files=all",
];
const MAX_ALL_CHANGES_BYTES: usize = 16 * 1024 * 1024;
const MAX_STATUS_BYTES: usize = 4 * 1024 * 1024;
const MAX_NUMSTAT_PATH_ARG_BYTES: usize = 16 * 1024;
pub(crate) type NumstatCounts = (Option<u64>, Option<u64>);
pub(crate) type NumstatByPath = HashMap<String, NumstatCounts>;
pub(crate) type StatusCounts = (NumstatByPath, NumstatByPath);

pub async fn status(workspace: &Workspace) -> AppResult<RootRepositoryStatus> {
    status_inner(workspace, true).await
}

pub(crate) async fn status_without_index_refresh(
    workspace: &Workspace,
) -> AppResult<RootRepositoryStatus> {
    status_inner(workspace, false).await
}

fn name_as_on_disk(workspace: &Workspace, changes: &mut [FileChange]) {
    for change in changes {
        for resource in std::iter::once(&mut change.resource).chain(&mut change.original_resource) {
            if let Ok(identity) = workspace.git_resource_identity(resource) {
                *resource = identity;
            }
        }
    }
}

/// Every change, also those that [`status`] leaves out of its capped list.
pub(crate) async fn all_changes(workspace: &Workspace) -> AppResult<Vec<FileChange>> {
    let root = workspace.root();
    if !matches!(repository_boundary(root).await?, RepositoryBoundary::Exact) {
        return Err(AppError::InvalidRequest(
            "Git mutations require a Project root that equals the repository top level".into(),
        ));
    }
    let output = run_git(root, &STATUS_ARGUMENTS, MAX_ALL_CHANGES_BYTES).await?;
    ensure_success(&output)?;
    let (root_id, is_cut) = (workspace.root_id(), output.stdout_truncated);
    let mut parsed = parse_status(root_id, &output.stdout, is_cut, usize::MAX)?;
    if parsed.truncated {
        return Err(AppError::ResourceLimit(
            "There are too many changed files to change them all at once. Use Git itself.".into(),
        ));
    }
    name_as_on_disk(workspace, &mut parsed.changes);
    Ok(parsed.changes)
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
            boundary => {
                let elapsed_ms = started.elapsed().as_millis() as u64;
                return Ok(match (unusable_git_entry(workspace.root()), boundary) {
                    (Some(message), _) => RootRepositoryStatus {
                        message: Some(message.into()),
                        ..RootRepositoryStatus::not_repository(workspace.root_id(), elapsed_ms)
                    },
                    (None, RepositoryBoundary::Nested) => {
                        RootRepositoryStatus::repository_subdirectory(
                            workspace.root_id(),
                            elapsed_ms,
                        )
                    }
                    (None, _) => {
                        RootRepositoryStatus::not_repository(workspace.root_id(), elapsed_ms)
                    }
                });
            }
        }
    }
    let status_started = Instant::now();
    let status_output = run_git(workspace.root(), &STATUS_ARGUMENTS, MAX_STATUS_BYTES).await?;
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
        MAX_CHANGES,
    )?;
    name_as_on_disk(workspace, &mut changes);
    let worktree_stat_hash =
        status_cache::enrich_blob_hashes_and_stat_key(workspace.root(), &mut changes).await;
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
    let ((tracked, untracked), numstat_truncated) = if changes.is_empty() {
        Default::default()
    } else {
        let numstat_key = (ref_stamp, status_hash, worktree_stat_hash);
        if let Some(cached) = status_cache::get_numstat(workspace.root(), numstat_key) {
            cached
        } else {
            let base = &metadata.diff_base;
            let new_files = untracked_line_counts(workspace.clone(), changes.clone()).await;
            match numstat_for_paths(workspace, base, &numstat_paths).await? {
                Some((stats, truncated)) => {
                    let stats = (stats, new_files);
                    status_cache::put_numstat(workspace.root(), numstat_key, &stats, truncated);
                    (stats, truncated)
                }
                None => {
                    let mut readable = numstat_paths;
                    readable.retain(|path| !is_unreadable(&workspace.root().join(path)));
                    let counted = numstat_for_paths(workspace, base, &readable).await?;
                    let (stats, truncated) = counted.unwrap_or_default();
                    ((stats, new_files), truncated)
                }
            }
        }
    };
    for change in &mut changes {
        let is_untracked = change.worktree_status == "untracked";
        let stats = if is_untracked { &untracked } else { &tracked };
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

/// The root holds its own `.git`, yet Git did not open it as this folder's
/// repository: a damaged `.git` directory, a `gitdir:` file naming a moved or
/// missing Git directory (a relocated submodule or worktree), or one Git
/// refuses to trust. Saying so beats calling the folder "not a repository" or
/// pointing at a parent repository Git fell back to.
fn unusable_git_entry(root: &std::path::Path) -> Option<&'static str> {
    let entry = root.join(".git");
    std::fs::symlink_metadata(&entry).ok()?;
    Some(if entry.is_file() {
        "This folder's .git file points to a Git directory that is missing or unreadable, \
         as after moving a submodule or worktree. Fix the gitdir path in .git or remove it \
         to use Source Control."
    } else {
        "This folder's .git directory is not a Git repository Git can open: it may be \
         damaged or owned by another user. Repair it, or remove it to use Source Control."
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

pub(crate) fn canonicalize_numstat_paths(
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
            Ok(Err(error)) => RootRepositoryStatus::unavailable(root_id, error.public_message()),
            Err(error) => RootRepositoryStatus::unavailable(
                root_id,
                format!("Git status task failed: {error}"),
            ),
        });
    }
    let mut roots = results.into_iter().flatten().collect::<Vec<_>>();
    // One change budget for the whole project: later roots get what earlier roots left, and a
    // root cut by the budget reports truncation so the UI shows its cap notice. Conflicts of
    // every root come before other changes, because a person has to resolve them.
    let changes = roots.iter().flat_map(|root| &root.changes);
    let conflicts = changes.filter(|change| is_conflicted(change)).count();
    let mut conflicts_left = conflicts.min(MAX_CHANGES);
    let mut others_left = MAX_CHANGES - conflicts_left;
    for root in &mut roots {
        let before = root.changes.len();
        root.changes.retain(|change| {
            let left = if is_conflicted(change) {
                &mut conflicts_left
            } else {
                &mut others_left
            };
            let is_kept = *left > 0;
            *left -= usize::from(is_kept);
            is_kept
        });
        if root.changes.len() < before {
            root.truncated = true;
            root.changes_overflowed = true;
        }
    }
    ProjectRepositoryStatus {
        truncated: roots.iter().any(|root| root.truncated),
        roots,
        elapsed_ms: started.elapsed().as_millis() as u64,
    }
}

fn is_unreadable(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|entry| {
        let is_other = !entry.is_file() && !entry.is_dir() && !entry.is_symlink();
        is_other || entry.is_file() && File::open(path).is_err()
    })
}

/// `None` when Git refuses, as it does for all paths when it cannot read one of them.
async fn numstat_for_paths(
    workspace: &Workspace,
    base: &str,
    paths: &[&str],
) -> AppResult<Option<(NumstatByPath, bool)>> {
    if paths.is_empty() {
        return Ok(Some(Default::default()));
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
    if !output.status.success() {
        return Ok(None);
    }
    let mut stats = HashMap::new();
    let truncated = merge_numstat(&mut stats, &output.stdout, output.stdout_truncated)?;
    let stats = canonicalize_numstat_paths(workspace, stats)?;
    Ok(Some((stats, truncated)))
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
