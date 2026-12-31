use std::time::Instant;

use sage_core::error::{AppError, AppResult};
use sage_domain::repository::{FileChange, RootRepositoryStatus};
use sage_workspace::Workspace;

use crate::{
    RepositoryBoundary,
    branches::LocalBranchList,
    change_stamp::{RepoStamps, repo_stamps},
    ensure_success,
    parse::{MAX_CHANGES, NumstatByPath, ParsedStatus, parse_status},
    repository_boundary, run_git, status_cache,
    status_coalesce::{
        DeferredStatusWork, FastStatusResult, StatusEnrichment, apply_status_enrichment,
        coalesce_deferred, coalesce_fast,
    },
    status_numstat::complete_deferred_inner,
};

pub(crate) const STATUS_ARGUMENTS: [&str; 5] = [
    "status",
    "--branch",
    "--porcelain=v2",
    "-z",
    "--untracked-files=all",
];
const MAX_ALL_CHANGES_BYTES: usize = 16 * 1024 * 1024;
const MAX_STATUS_BYTES: usize = 4 * 1024 * 1024;
pub(crate) type StatusCounts = (NumstatByPath, NumstatByPath);

pub async fn status(workspace: &Workspace) -> AppResult<RootRepositoryStatus> {
    let started = Instant::now();
    let (mut fast, deferred) = status_fast(workspace).await?;
    if let Some(work) = deferred {
        let enrichment = complete_deferred_status(workspace, &work).await?;
        apply_status_enrichment(&mut fast, enrichment);
        fast.elapsed_ms = started.elapsed().as_millis() as u64;
    }
    Ok(fast)
}

pub async fn status_fast(
    workspace: &Workspace,
) -> AppResult<(RootRepositoryStatus, Option<DeferredStatusWork>)> {
    let ws = workspace.clone();
    let fast = coalesce_fast(workspace.root(), workspace.root_id(), move || async move {
        status_fast_inner(&ws, true).await
    })
    .await?;
    Ok((fast.status, fast.deferred))
}

pub async fn complete_deferred_status(
    workspace: &Workspace,
    work: &DeferredStatusWork,
) -> AppResult<StatusEnrichment> {
    let ws = workspace.clone();
    let owned = work.clone();
    coalesce_deferred(workspace.root(), work, move || async move {
        complete_deferred_inner(&ws, &owned).await
    })
    .await
}

pub(crate) async fn status_fast_no_index_refresh(
    workspace: &Workspace,
) -> AppResult<FastStatusResult> {
    let ws = workspace.clone();
    coalesce_fast(workspace.root(), workspace.root_id(), move || async move {
        status_fast_inner(&ws, false).await
    })
    .await
}

pub(crate) async fn status_no_index_refresh_coalesced(
    workspace: &Workspace,
) -> AppResult<RootRepositoryStatus> {
    let started = Instant::now();
    let mut fast = status_fast_no_index_refresh(workspace).await?;
    if let Some(work) = fast.deferred {
        let enrichment = complete_deferred_status(workspace, &work).await?;
        apply_status_enrichment(&mut fast.status, enrichment);
        fast.status.elapsed_ms = started.elapsed().as_millis() as u64;
    }
    Ok(fast.status)
}

pub(crate) async fn status_without_index_refresh(
    workspace: &Workspace,
) -> AppResult<RootRepositoryStatus> {
    let started = Instant::now();
    let mut fast = status_fast_inner(workspace, false).await?;
    if let Some(work) = fast.deferred {
        let enrichment = complete_deferred_inner(workspace, &work).await?;
        apply_status_enrichment(&mut fast.status, enrichment);
        fast.status.elapsed_ms = started.elapsed().as_millis() as u64;
    }
    Ok(fast.status)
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

async fn status_fast_inner(
    workspace: &Workspace,
    allow_index_refresh: bool,
) -> AppResult<FastStatusResult> {
    let started = Instant::now();
    match repository_boundary(workspace.root()).await? {
        RepositoryBoundary::Exact => {}
        boundary => {
            let elapsed_ms = started.elapsed().as_millis() as u64;
            let status = match (unusable_git_entry(workspace.root()), boundary) {
                (Some(message), _) => RootRepositoryStatus {
                    message: Some(message.into()),
                    ..RootRepositoryStatus::not_repository(workspace.root_id(), elapsed_ms)
                },
                (None, RepositoryBoundary::Nested) => {
                    RootRepositoryStatus::repository_subdirectory(workspace.root_id(), elapsed_ms)
                }
                (None, _) => RootRepositoryStatus::not_repository(workspace.root_id(), elapsed_ms),
            };
            return Ok(FastStatusResult {
                status,
                deferred: None,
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

    let cached_meta = status_cache::get_ref_metadata(
        workspace.root(),
        ref_stamp,
        branch_oid.as_deref(),
        branch.as_deref(),
    );
    let needs_ref_metadata = cached_meta.is_none();
    let (listed, history, remotes, in_progress, cached_diff_base) = match cached_meta {
        Some(meta) => (
            crate::branches::compose_current_named_branch(meta.branches, branch.as_deref()),
            meta.history,
            meta.remotes,
            meta.in_progress,
            Some(meta.diff_base),
        ),
        None => (
            crate::branches::compose_current_named_branch(
                LocalBranchList {
                    names: Vec::new(),
                    truncated: false,
                },
                branch.as_deref(),
            ),
            crate::history::RecentCommitList {
                commits: Vec::new(),
                truncated: false,
            },
            crate::remotes::RemoteList {
                names: Vec::new(),
                truncated: false,
            },
            crate::in_progress::in_progress(workspace).await?,
            None,
        ),
    };

    let numstat_key = (ref_stamp, status_hash, worktree_stat_hash);
    let (needs_numstat, numstat_truncated) = if changes.is_empty() {
        (false, false)
    } else if let Some(((tracked, untracked), truncated)) =
        status_cache::get_numstat(workspace.root(), numstat_key)
    {
        for change in &mut changes {
            let stats = if change.worktree_status == "untracked" {
                &untracked
            } else {
                &tracked
            };
            if let Some((additions, deletions)) = stats.get(&change.resource.relative_path) {
                change.additions = *additions;
                change.deletions = *deletions;
            }
        }
        (false, truncated)
    } else {
        (true, false)
    };

    let deferred = (needs_ref_metadata || needs_numstat).then(|| DeferredStatusWork {
        root_id: workspace.root_id().into(),
        ref_stamp,
        status_hash,
        worktree_stat_hash,
        branch: branch.clone(),
        branch_oid,
        needs_ref_metadata,
        cached_diff_base,
        needs_numstat,
        changes: if needs_numstat {
            changes.clone()
        } else {
            Vec::new()
        },
    });
    let has_named_branch = crate::branches::named_branch(branch.as_deref()).is_some();

    Ok(FastStatusResult {
        status: RootRepositoryStatus {
            root_id: workspace.root_id().into(),
            state: "repository".into(),
            branch,
            upstream: has_named_branch.then_some(upstream).flatten(),
            ahead: if has_named_branch { ahead } else { 0 },
            behind: if has_named_branch { behind } else { 0 },
            branches: listed.names,
            branches_truncated: listed.truncated,
            recent_commits: history.commits,
            recent_commits_truncated: history.truncated,
            remotes: remotes.names,
            remotes_truncated: remotes.truncated,
            merge_in_progress: in_progress.merge,
            rebase_in_progress: in_progress.rebase,
            cherry_pick_in_progress: in_progress.cherry_pick,
            revert_in_progress: in_progress.revert,
            changes,
            truncated: parser_truncated || numstat_truncated,
            changes_overflowed,
            elapsed_ms: started.elapsed().as_millis() as u64,
            message: None,
        },
        deferred,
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
