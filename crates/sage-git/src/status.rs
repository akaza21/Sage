use std::{sync::Arc, time::Instant};

use sage_core::error::{AppError, AppResult};

use crate::{
    RepositoryBoundary,
    change_stamp::{RepoStamps, repo_stamps},
    diff::untracked_line_counts,
    ensure_success,
    parse::{MAX_CHANGES, Need, NumstatByPath, ParsedStatus, change_need, parse_status},
    repository_boundary, repository_diff_base, run_git,
    status_cache::{self, CachedRefMetadata},
    status_numstat::{is_unreadable, numstat_for_paths, tracked_numstat_paths},
};
use sage_domain::repository::{FileChange, ProjectRepositoryStatus, RootRepositoryStatus};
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
const MAX_CONCURRENT_ROOTS: usize = 4;
pub(crate) type StatusCounts = (NumstatByPath, NumstatByPath);

pub async fn status(workspace: &Workspace) -> AppResult<RootRepositoryStatus> {
    status_inner(workspace, true).await
}

pub(crate) async fn status_without_index_refresh(
    workspace: &Workspace,
) -> AppResult<RootRepositoryStatus> {
    status_inner(workspace, false).await
}

pub(crate) fn name_as_on_disk(workspace: &Workspace, changes: &mut [FileChange]) {
    for change in changes {
        for resource in std::iter::once(&mut change.resource).chain(&mut change.original_resource) {
            if let Ok(identity) = workspace.git_resource_identity(resource) {
                *resource = identity;
            }
        }
    }
}

/// Every change, also those that [`status`] leaves out of its capped list.
pub(crate) async fn all_changes(workspace: &Workspace) -> AppResult<ParsedStatus> {
    let mut parsed = all_changes_as_git_names_them(workspace).await?;
    name_as_on_disk(workspace, &mut parsed.changes);
    Ok(parsed)
}

pub(crate) async fn all_changes_as_git_names_them(
    workspace: &Workspace,
) -> AppResult<ParsedStatus> {
    let root = workspace.root();
    if !matches!(repository_boundary(root).await?, RepositoryBoundary::Exact) {
        return Err(AppError::InvalidRequest(
            "Git mutations require a Project root that equals the repository top level".into(),
        ));
    }
    let output = run_git(root, &STATUS_ARGUMENTS, MAX_ALL_CHANGES_BYTES).await?;
    ensure_success(&output)?;
    let (root_id, is_cut) = (workspace.root_id(), output.stdout_truncated);
    let parsed = parse_status(root_id, &output.stdout, is_cut, usize::MAX)?;
    if parsed.truncated {
        return Err(AppError::ResourceLimit(
            "There are too many changed files to change them all at once. Use Git itself.".into(),
        ));
    }
    Ok(parsed)
}

pub(crate) async fn status_inner(
    workspace: &Workspace,
    allow_index_refresh: bool,
) -> AppResult<RootRepositoryStatus> {
    let started = Instant::now();
    match repository_boundary(workspace.root()).await? {
        RepositoryBoundary::Exact => {}
        boundary => {
            let elapsed_ms = started.elapsed().as_millis() as u64;
            return Ok(match (unusable_git_entry(workspace.root()), boundary) {
                (Some(message), _) => RootRepositoryStatus {
                    message: Some(message.into()),
                    ..RootRepositoryStatus::not_repository(workspace.root_id(), elapsed_ms)
                },
                (None, RepositoryBoundary::Nested) => {
                    RootRepositoryStatus::repository_subdirectory(workspace.root_id(), elapsed_ms)
                }
                (None, _) => RootRepositoryStatus::not_repository(workspace.root_id(), elapsed_ms),
            });
        }
    }
    let root_buf = workspace.root().to_path_buf();
    let stamps_task = tokio::task::spawn_blocking(move || repo_stamps(&root_buf));
    let status_started = Instant::now();
    let (status_output, stamps) = tokio::join!(
        run_git(workspace.root(), &STATUS_ARGUMENTS, MAX_STATUS_BYTES),
        stamps_task,
    );
    let status_output = status_output?;
    ensure_success(&status_output)?;
    let status_elapsed = status_started.elapsed();
    let RepoStamps {
        change: stamp,
        refs: ref_stamp,
        ..
    } = stamps.unwrap_or(RepoStamps {
        change: 0,
        refs: 0,
        stash: 0,
    });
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
        names_all: _,
    } = parse_status(
        workspace.root_id(),
        &status_output.stdout,
        status_output.stdout_truncated,
        MAX_CHANGES,
    )?;
    name_as_on_disk(workspace, &mut changes);
    let worktree_stat_hash =
        status_cache::enrich_blob_hashes_and_stat_key(workspace.root(), &mut changes).await;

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
            let (new_files, numstat_res) = tokio::join!(
                untracked_line_counts(workspace.clone(), changes.clone()),
                numstat_for_paths(workspace, base, &numstat_paths),
            );
            match numstat_res? {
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

pub async fn project_status(
    roots: Vec<(String, Result<Workspace, String>)>,
) -> ProjectRepositoryStatus {
    let started = Instant::now();
    let mut results: Vec<Option<(RootRepositoryStatus, Vec<RootRepositoryStatus>)>> =
        vec![None; roots.len()];
    let mut tasks = Vec::with_capacity(roots.len());
    let semaphore = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_ROOTS));
    for (index, (root_id, workspace)) in roots.into_iter().enumerate() {
        match workspace {
            Ok(workspace) => {
                let semaphore = Arc::clone(&semaphore);
                tasks.push((
                    index,
                    root_id,
                    tokio::spawn(async move {
                        let permit = Arc::clone(&semaphore).acquire_owned().await;
                        let res = status(&workspace).await;
                        drop(permit);
                        match res {
                            Ok(st) if st.state == "notRepository" && st.message.is_none() => {
                                let children = crate::child_repos::discover_child_statuses(
                                    &workspace, &semaphore,
                                )
                                .await;
                                Ok((st, children))
                            }
                            other => other.map(|st| (st, Vec::new())),
                        }
                    }),
                ));
            }
            Err(message) => {
                results[index] = Some((
                    RootRepositoryStatus::unavailable(root_id, message),
                    Vec::new(),
                ))
            }
        }
    }
    for (index, root_id, task) in tasks {
        results[index] = Some(match task.await {
            Ok(Ok(pair)) => pair,
            Ok(Err(error)) => (
                RootRepositoryStatus::unavailable(root_id, error.public_message()),
                Vec::new(),
            ),
            Err(error) => (
                RootRepositoryStatus::unavailable(
                    root_id,
                    format!("Git status task failed: {error}"),
                ),
                Vec::new(),
            ),
        });
    }
    let mut roots = Vec::with_capacity(results.len());
    let mut child_repos = Vec::new();
    for (root, children) in results.into_iter().flatten() {
        roots.push(root);
        child_repos.extend(children);
    }
    share_change_budget(&mut roots, &mut child_repos);
    ProjectRepositoryStatus {
        truncated: roots.iter().chain(&child_repos).any(|root| root.truncated),
        roots,
        child_repos,
        elapsed_ms: started.elapsed().as_millis() as u64,
    }
}

fn share_change_budget(
    roots: &mut [RootRepositoryStatus],
    child_repos: &mut [RootRepositoryStatus],
) {
    let count = |root: &RootRepositoryStatus, wanted: fn(Need) -> bool| {
        let needs = root.changes.iter().map(change_need);
        needs.filter(|need| wanted(*need)).count()
    };
    let conflicts: Vec<_> = roots
        .iter()
        .chain(child_repos.iter())
        .map(|root| count(root, |need| need == Need::Conflict))
        .collect();
    let others: Vec<_> = roots
        .iter()
        .chain(child_repos.iter())
        .map(|root| count(root, |need| need != Need::Conflict))
        .collect();
    let conflicts = fair_shares(&conflicts, MAX_CHANGES);
    let others = fair_shares(&others, MAX_CHANGES - conflicts.iter().sum::<usize>());
    for ((root, conflicts), others) in roots
        .iter_mut()
        .chain(child_repos.iter_mut())
        .zip(conflicts)
        .zip(others)
    {
        let staged = count(root, |need| need == Need::Staged).min(others);
        let mut left = [conflicts, staged, others - staged];
        let before = root.changes.len();
        root.changes.retain(|change| {
            let left = &mut left[change_need(change) as usize];
            let is_kept = *left > 0;
            *left -= usize::from(is_kept);
            is_kept
        });
        if root.changes.len() < before {
            root.truncated = true;
            root.changes_overflowed = true;
        }
    }
}

fn fair_shares(wanted: &[usize], mut budget: usize) -> Vec<usize> {
    let mut order: Vec<_> = (0..wanted.len()).collect();
    order.sort_by_key(|place| wanted[*place]);
    let mut shares = vec![0; wanted.len()];
    for (done, place) in order.into_iter().enumerate() {
        shares[place] = wanted[place].min(budget.div_ceil(wanted.len() - done));
        budget -= shares[place];
    }
    shares
}

#[cfg(test)]
mod tests {
    use sage_test_support::temp_dir::TestTempDir;

    use super::*;
    use crate::test_fixture::{commit_file, init};

    #[tokio::test]
    async fn unchanged_status_refresh_spawns_at_most_one_git_process() {
        let root = TestTempDir::new("sage-status-refresh");
        init(&root);
        commit_file(&root, "tracked.txt", "before\n");
        let workspace = Workspace::open("project-test", "root-test", root.path()).unwrap();
        let counts = crate::process::GitCommandCounts::observe(&root);
        let foreground = || counts.total() - counts.count("index refresh");

        std::fs::write(root.join("tracked.txt"), "after\n").unwrap();
        let first = status(&workspace).await.unwrap();
        assert_eq!(first.changes.len(), 1);
        assert_eq!(first.changes[0].additions, Some(1));
        assert_eq!(first.changes[0].deletions, Some(1));
        assert!(first.changes[0].blob_hash.is_some());

        counts.reset();
        let second = status(&workspace).await.unwrap();
        assert_eq!(second.changes, first.changes);
        assert_eq!(second.branches, first.branches);
        assert_eq!(second.recent_commits, first.recent_commits);
        assert_eq!((counts.count("status"), foreground()), (1, 1));

        counts.reset();
        std::fs::write(root.join("tracked.txt"), "after\nsecond line\n").unwrap();
        let third = status(&workspace).await.unwrap();
        assert_eq!(third.changes[0].additions, Some(2));
        assert_eq!((counts.count("diff"), foreground()), (1, 2));

        counts.reset();
        let _ = crate::in_progress::in_progress(&workspace).await.unwrap();
        assert_eq!(counts.total(), 0);
    }

    #[tokio::test]
    async fn an_index_without_a_checksum_is_locked_for_the_whole_refresh() {
        let root = TestTempDir::new_canonical("sage-index-refresh");
        init(&root);
        commit_file(&root, "tracked.txt", "text");
        let index = root.join(".git/index");
        let mut without_checksum = std::fs::read(&index).unwrap();
        let end = without_checksum.len() - 20;
        without_checksum[end..].fill(0);
        let counts = crate::process::GitCommandCounts::observe(&root);
        let ran = || (counts.count("index refresh"), counts.count("update-index"));
        status_cache::refresh_index(&root).await;
        assert_eq!(ran(), (1, 0));
        std::fs::write(&index, without_checksum).unwrap();
        status_cache::refresh_index(&root).await;
        assert_eq!(ran(), (1, 1));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn status_keeps_working_with_non_utf8_tracked_and_untracked_paths() {
        use std::{ffi::OsStr, fs, os::unix::ffi::OsStrExt};

        let root = TestTempDir::new("sage-status-names");
        init(&root);
        let tracked = root.join(OsStr::from_bytes(b"tracked-\xff.txt"));
        fs::write(&tracked, "before\n").unwrap();
        commit_file(&root, "ordinary.txt", "before\n");
        fs::write(&tracked, "after\n").unwrap();
        fs::write(root.join(OsStr::from_bytes(b"untracked-\xff.txt")), "new\n").unwrap();
        fs::write(root.join("ordinary.txt"), "after\n").unwrap();
        let workspace = Workspace::open("project-test", "root-test", root.path()).unwrap();
        let result = status(&workspace).await.unwrap();
        assert_eq!(result.changes.len(), 1);
        assert_eq!(result.changes[0].resource.relative_path, "ordinary.txt");
        assert_eq!(result.changes[0].additions, Some(1));
    }
}
