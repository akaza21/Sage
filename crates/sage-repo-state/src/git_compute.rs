//! Off-UI-thread stamp checks and two-phase Git status computation for repository state snapshots.

use std::{
    collections::hash_map::DefaultHasher,
    hash::Hasher,
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime},
};

use sage_domain::repository::ProjectRepositoryStatus;
use sage_git::{
    StagedProjectStatus,
    change_stamp::{change_stamp, repo_stamps},
};
use sage_workspace::Workspace;

use crate::{
    Inner,
    branch_hint::{collect_pre_status_child_stamps, dir_mtime, fold_repo_stamps},
};

/// Watcher and edit bursts settle before one status run: it starts this long after the last one.
pub(crate) const BURST_DEBOUNCE: Duration = Duration::from_millis(250);
/// Requests that land together (a turn ending while a rail action re-reads) share one run.
pub(crate) const COALESCE_WINDOW: Duration = Duration::from_millis(10);

type RootPairs = Vec<(String, Result<Workspace, String>)>;

#[derive(Debug, Clone, Default)]
pub(crate) struct SnapshotStamps {
    pub(crate) stamps: Vec<(String, u64)>,
    pub(crate) child_stamps: Vec<(PathBuf, u64)>,
    pub(crate) parent_mtimes: Vec<(PathBuf, Option<SystemTime>)>,
    pub(crate) ref_stamp: u64,
    pub(crate) stash_stamp: u64,
}

/// One project's Git status as of `generation`.
#[derive(Debug)]
pub struct ProjectRepoSnapshot {
    pub project_id: String,
    pub generation: u64,
    pub status: ProjectRepositoryStatus,
    pub(crate) stamps: SnapshotStamps,
    /// Complete watcher Git generation captured just before status ran, if watched.
    pub(crate) watch_git_gen: Option<u64>,
}

impl ProjectRepoSnapshot {
    pub fn from_status(
        project_id: String,
        generation: u64,
        status: ProjectRepositoryStatus,
    ) -> Self {
        Self {
            project_id,
            generation,
            status,
            stamps: SnapshotStamps::default(),
            watch_git_gen: None,
        }
    }

    pub fn watch_git_gen(&self) -> Option<u64> {
        self.watch_git_gen
    }

    pub(crate) fn has_unavailable_root(&self) -> bool {
        self.status
            .roots
            .iter()
            .any(|root| root.state == "unavailable")
    }
}

/// Why a refresh was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshReason {
    ProjectActivated,
    TurnSettled,
    GitMutation,
    /// A file save or Explorer create/rename/trash inside Sage.
    WorkspaceEdit,
    FileWatch,
    Focus,
    UserRefresh,
}

impl RefreshReason {
    pub(crate) fn debounce(self) -> Duration {
        if self.comes_in_bursts() {
            BURST_DEBOUNCE
        } else {
            COALESCE_WINDOW
        }
    }

    pub(crate) fn comes_in_bursts(self) -> bool {
        matches!(self, Self::FileWatch | Self::WorkspaceEdit)
    }

    pub(crate) fn requires_git(self) -> bool {
        matches!(
            self,
            Self::UserRefresh | Self::GitMutation | Self::WorkspaceEdit | Self::FileWatch
        )
    }
}

/// A burst that never settles still gets a status run this long after it began.
const LONGEST_BURST: Duration = Duration::from_secs(2);

#[derive(Clone, Copy)]
pub(crate) struct Due {
    pub(crate) at: tokio::time::Instant,
    latest: tokio::time::Instant,
    pub(crate) force_git: bool,
}

impl Due {
    pub(crate) fn new(reason: RefreshReason) -> Self {
        let now = tokio::time::Instant::now();
        let at = now + reason.debounce();
        let latest = if reason.comes_in_bursts() {
            now + LONGEST_BURST
        } else {
            at
        };
        Self {
            at,
            latest,
            force_git: reason.requires_git(),
        }
    }

    pub(crate) fn ask_again(&mut self, reason: RefreshReason) {
        let force_git = self.force_git || reason.requires_git();
        let next = Self::new(reason);
        if reason.comes_in_bursts() {
            self.at = next.at.min(self.latest);
        } else if next.at < self.at {
            *self = next;
        }
        self.force_git = force_git;
    }
}

pub(crate) struct ComputedStagedGit {
    pub(crate) staged: StagedProjectStatus,
    pub(crate) stamps: SnapshotStamps,
}

/// Returns `Some(true)` when every root/child stamp and parent directory mtime
/// matches `stamps`, `Some(false)` when something moved, or `None` when the
/// roots resolver itself failed.
pub(crate) fn stamps_unchanged_sync(
    inner: &Inner,
    project_id: &str,
    stamps: &SnapshotStamps,
) -> Option<bool> {
    let roots = (inner.roots)(project_id).ok()?;
    let moved = roots.len() != stamps.stamps.len()
        || roots.iter().any(|root| {
            let held = stamps.stamps.iter().find(|(rid, _)| *rid == root.root_id);
            held.map(|(_, stamp)| *stamp) != Some(change_stamp(&root.path))
        })
        || stamps
            .child_stamps
            .iter()
            .any(|(path, stamp)| change_stamp(path) != *stamp)
        || stamps
            .parent_mtimes
            .iter()
            .any(|(path, mtime)| dir_mtime(path) != *mtime);
    Some(!moved)
}

pub(crate) async fn stamps_unchanged(
    inner: &Arc<Inner>,
    project_id: &str,
    stamps: SnapshotStamps,
) -> bool {
    let inner = Arc::clone(inner);
    let id = project_id.to_owned();
    tokio::task::spawn_blocking(move || stamps_unchanged_sync(&inner, &id, &stamps) == Some(true))
        .await
        .unwrap_or(false)
}

pub(crate) async fn compute_staged(
    inner: &Arc<Inner>,
    project_id: &str,
) -> Option<ComputedStagedGit> {
    let (resolver, id) = (Arc::clone(&inner.roots), project_id.to_owned());
    let (pairs, stamps, child_stamps, raw_parent_mtimes, ref_stamp, stash_stamp) =
        tokio::task::spawn_blocking(move || {
            let roots = resolver(&id).ok()?;
            let (mut ref_h, mut stash_h) = (DefaultHasher::new(), DefaultHasher::new());
            let mut stamps = Vec::with_capacity(roots.len());
            let mut child_stamps = Vec::new();
            let mut raw_parent_mtimes = Vec::new();
            let mut pairs: RootPairs = Vec::with_capacity(roots.len());
            for root in roots {
                let s = repo_stamps(&root.path);
                stamps.push((root.root_id.clone(), s.change));
                fold_repo_stamps(&root.root_id, s, &mut ref_h, &mut stash_h);
                collect_pre_status_child_stamps(
                    &root.root_id,
                    &root.path,
                    &mut ref_h,
                    &mut stash_h,
                    &mut child_stamps,
                    &mut raw_parent_mtimes,
                );
                let ws = Workspace::open(&id, &root.root_id, &root.path)
                    .map_err(|error| error.public_message());
                pairs.push((root.root_id, ws));
            }
            Some((
                pairs,
                stamps,
                child_stamps,
                raw_parent_mtimes,
                ref_h.finish(),
                stash_h.finish(),
            ))
        })
        .await
        .ok()??;
    let staged = sage_git::project_status_staged(pairs).await;
    let parent_mtimes = raw_parent_mtimes
        .into_iter()
        .filter(|(rid, _, _)| {
            staged
                .status
                .roots
                .iter()
                .any(|r| r.root_id == *rid && r.state == "notRepository" && r.message.is_none())
        })
        .map(|(_, path, mtime)| (path, mtime))
        .collect();
    Some(ComputedStagedGit {
        staged,
        stamps: SnapshotStamps {
            stamps,
            child_stamps,
            parent_mtimes,
            ref_stamp,
            stash_stamp,
        },
    })
}
