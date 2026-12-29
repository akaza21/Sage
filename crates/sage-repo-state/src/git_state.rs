//! Per-project Git status snapshots. Requests for one project coalesce: while
//! a run is queued every request joins it; while it runs, requests collapse
//! into exactly one follow-up run. Every stored snapshot takes the next value
//! of one global, monotone generation, so a consumer can always drop an
//! older snapshot.

use sage_core::sync::lock;
use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    hash::Hasher,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

use sage_domain::repository::ProjectRepositoryStatus;
use sage_git::change_stamp::{change_stamp, repo_stamps};
use sage_workspace::Workspace;
use tokio::{sync::watch, time::Instant};

use crate::{
    BranchHint, Inner, RepoStateEvent, RepoStateService, branch_hint,
    branch_hint::{collect_pre_status_child_stamps, dir_mtime, fold_repo_stamps},
};

/// Matches `sage-git`'s status cache (`MAX_CACHED_REPOS`).
const MAX_PROJECTS: usize = 32;
/// Watcher and edit bursts settle before one status run: it starts this long after the last one.
const BURST_DEBOUNCE: Duration = Duration::from_millis(250);
/// A burst that never settles still gets a status run this long after it began.
const LONGEST_BURST: Duration = Duration::from_secs(2);
/// Requests that land together (a turn ending while a rail action re-reads) share one run.
const COALESCE_WINDOW: Duration = Duration::from_millis(10);

/// One project's Git status as of `generation`.
#[derive(Debug)]
pub struct ProjectRepoSnapshot {
    pub project_id: String,
    pub generation: u64,
    pub status: ProjectRepositoryStatus,
    /// `change_stamp` of each root, taken just before the status run.
    stamps: Vec<(String, u64)>,
    /// `change_stamp` of each discovered depth-1 child repo.
    child_stamps: Vec<(PathBuf, u64)>,
    /// Directory mtime of `notRepository` roots so added/removed child repos revalidate.
    parent_mtimes: Vec<(PathBuf, Option<SystemTime>)>,
    ref_stamp: u64,
    stash_stamp: u64,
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
            stamps: Vec::new(),
            child_stamps: Vec::new(),
            parent_mtimes: Vec::new(),
            ref_stamp: 0,
            stash_stamp: 0,
        }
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
    fn debounce(self) -> Duration {
        if self.comes_in_bursts() {
            BURST_DEBOUNCE
        } else {
            COALESCE_WINDOW
        }
    }

    fn comes_in_bursts(self) -> bool {
        matches!(self, Self::FileWatch | Self::WorkspaceEdit)
    }
}

#[derive(Clone, Copy)]
struct Due {
    at: Instant,
    latest: Instant,
}

impl Due {
    fn new(reason: RefreshReason) -> Self {
        let now = Instant::now();
        let at = now + reason.debounce();
        let latest = if reason.comes_in_bursts() {
            now + LONGEST_BURST
        } else {
            at
        };
        Self { at, latest }
    }

    fn ask_again(&mut self, reason: RefreshReason) {
        let next = Self::new(reason);
        if reason.comes_in_bursts() {
            self.at = next.at.min(self.latest);
        } else if next.at < self.at {
            *self = next;
        }
    }
}

enum Phase {
    Idle,
    Queued(Due),
    Running { rerun: Option<Due> },
}

struct Entry {
    snapshot: Option<Arc<ProjectRepoSnapshot>>,
    phase: Phase,
    used: u64,
    runs: watch::Sender<u64>,
}

#[derive(Default)]
pub(crate) struct GitStates {
    entries: Mutex<HashMap<String, Entry>>,
    held: watch::Sender<HashMap<String, usize>>,
    generation: AtomicU64,
    clock: AtomicU64,
}

/// While it lives, no refresh of the project starts; one runs afterwards if any was asked for.
pub struct RefreshHold {
    inner: Arc<Inner>,
    project_id: String,
}

impl Drop for RefreshHold {
    fn drop(&mut self) {
        self.inner.git.held.send_modify(|held| {
            if let Some(count) = held.get_mut(&self.project_id) {
                *count -= 1;
            }
            held.retain(|_, count| *count > 0);
        });
    }
}

impl GitStates {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        lock(&self.entries)
    }

    pub(crate) fn snapshot(&self, project_id: &str) -> Option<Arc<ProjectRepoSnapshot>> {
        self.lock()
            .get(project_id)
            .and_then(|entry| entry.snapshot.clone())
    }
}

impl RepoStateService {
    /// The last snapshot of `project_id`. Never blocks and never starts Git.
    pub fn snapshot(&self, project_id: &str) -> Option<Arc<ProjectRepoSnapshot>> {
        self.inner().git.snapshot(project_id)
    }

    /// Combined ref-only stamp of `project_id`'s latest snapshot (excludes index and `refs/stash`).
    pub fn ref_stamp(&self, project_id: &str) -> Option<u64> {
        self.snapshot(project_id).map(|snap| snap.ref_stamp)
    }

    /// Combined `refs/stash` stamp of `project_id`'s latest snapshot.
    pub fn stash_stamp(&self, project_id: &str) -> Option<u64> {
        self.snapshot(project_id).map(|snap| snap.stash_stamp)
    }

    /// True while a status run for `project_id` is queued or running.
    pub fn is_refreshing(&self, project_id: &str) -> bool {
        self.inner()
            .git
            .lock()
            .get(project_id)
            .is_some_and(|entry| !matches!(entry.phase, Phase::Idle))
    }

    /// Asks for a fresh snapshot; returns at once. The result arrives as
    /// [`RepoStateEvent::GitChanged`].
    pub fn refresh(&self, project_id: &str, reason: RefreshReason) {
        request(self.inner(), project_id, reason);
    }

    pub fn hold_refresh(&self, project_id: &str) -> RefreshHold {
        self.inner().git.held.send_modify(|held| {
            *held.entry(project_id.to_owned()).or_default() += 1;
        });
        RefreshHold {
            inner: Arc::clone(self.inner()),
            project_id: project_id.to_owned(),
        }
    }

    /// [`Self::refresh`], then waits for a run that started after this call.
    pub async fn refresh_and_wait(
        &self,
        project_id: &str,
        reason: RefreshReason,
    ) -> Option<Arc<ProjectRepoSnapshot>> {
        let (mut runs, target) = request(self.inner(), project_id, reason);
        let _ = runs.wait_for(|done| *done >= target).await;
        self.snapshot(project_id)
    }

    /// Refreshes only when a root's `change_stamp` moved since the last
    /// snapshot (a spawn-free check). Returns whether a refresh ran.
    pub async fn revalidate(&self, project_id: &str) -> bool {
        let inner = Arc::clone(self.inner());
        let id = project_id.to_owned();
        let changed = tokio::task::spawn_blocking(move || {
            let Some(snapshot) = inner.git.snapshot(&id) else {
                return true;
            };
            let Ok(roots) = (inner.roots)(&id) else {
                return false;
            };
            roots.len() != snapshot.stamps.len()
                || roots.iter().any(|root| {
                    let held = snapshot.stamps.iter().find(|(rid, _)| *rid == root.root_id);
                    held.map(|(_, stamp)| *stamp) != Some(change_stamp(&root.path))
                })
                || snapshot
                    .child_stamps
                    .iter()
                    .any(|(path, stamp)| change_stamp(path) != *stamp)
                || snapshot
                    .parent_mtimes
                    .iter()
                    .any(|(path, mtime)| dir_mtime(path) != *mtime)
        })
        .await
        .unwrap_or(false);
        if changed {
            self.refresh_and_wait(project_id, RefreshReason::Focus)
                .await;
        }
        changed
    }

    /// [`Self::revalidate`] without waiting.
    pub fn refresh_if_changed(&self, project_id: &str) {
        let service = self.clone();
        let id = project_id.to_owned();
        self.inner().runtime.spawn(async move {
            service.revalidate(&id).await;
        });
    }

    /// The first root's `HEAD`, read without Git. Reads the root list, so
    /// call it off the UI thread.
    pub fn project_branch_hint(&self, project_id: &str) -> Option<BranchHint> {
        let roots = (self.inner().roots)(project_id).ok()?;
        roots.iter().find_map(|root| branch_hint(&root.path))
    }
}

fn request(
    inner: &Arc<Inner>,
    project_id: &str,
    reason: RefreshReason,
) -> (watch::Receiver<u64>, u64) {
    let mut entries = inner.git.lock();
    if entries.len() >= MAX_PROJECTS && !entries.contains_key(project_id) {
        let idle = entries
            .iter()
            .filter(|(_, e)| matches!(e.phase, Phase::Idle))
            .min_by_key(|(_, e)| e.used)
            .map(|(id, _)| id.clone());
        if let Some(id) = idle {
            entries.remove(&id);
        }
    }
    let used = inner.git.clock.fetch_add(1, Ordering::Relaxed);
    let entry = entries
        .entry(project_id.to_owned())
        .or_insert_with(|| Entry {
            snapshot: None,
            phase: Phase::Idle,
            used,
            runs: watch::channel(0).0,
        });
    entry.used = used;
    let done = *entry.runs.borrow();
    let target = match &mut entry.phase {
        Phase::Idle => {
            entry.phase = Phase::Queued(Due::new(reason));
            inner
                .runtime
                .spawn(run(Arc::clone(inner), project_id.to_owned()));
            done + 1
        }
        Phase::Queued(due) => {
            due.ask_again(reason);
            done + 1
        }
        Phase::Running { rerun } => {
            match rerun {
                Some(due) => due.ask_again(reason),
                None => *rerun = Some(Due::new(reason)),
            }
            done + 2
        }
    };
    (entry.runs.subscribe(), target)
}

async fn wait_until_due(inner: &Inner, project_id: &str) {
    let due = || match inner.git.lock().get(project_id)?.phase {
        Phase::Queued(due) => Some(due.at),
        _ => None,
    };
    while let Some(at) = due().filter(|at| *at > Instant::now()) {
        tokio::time::sleep_until(at).await;
    }
}

async fn run(inner: Arc<Inner>, project_id: String) {
    let mut held = inner.git.held.subscribe();
    loop {
        wait_until_due(&inner, &project_id).await;
        let _ = held.wait_for(|held| !held.contains_key(&project_id)).await;
        if let Some(entry) = inner.git.lock().get_mut(&project_id) {
            entry.phase = Phase::Running { rerun: None };
        }
        let computed = compute(&inner, &project_id).await;
        let mut entries = inner.git.lock();
        let Some(entry) = entries.get_mut(&project_id) else {
            return;
        };
        let generation = computed.map(
            |(status, stamps, (child_stamps, parent_mtimes), ref_stamp, stash_stamp)| {
                let generation = inner.git.generation.fetch_add(1, Ordering::AcqRel) + 1;
                entry.snapshot = Some(Arc::new(ProjectRepoSnapshot {
                    project_id: project_id.clone(),
                    generation,
                    status,
                    stamps,
                    child_stamps,
                    parent_mtimes,
                    ref_stamp,
                    stash_stamp,
                }));
                generation
            },
        );
        entry.runs.send_modify(|done| *done += 1);
        let rerun = match entry.phase {
            Phase::Running { rerun } => rerun,
            _ => None,
        };
        entry.phase = rerun.map_or(Phase::Idle, Phase::Queued);
        drop(entries);
        let project_id = project_id.clone();
        inner.emit(match generation {
            Some(generation) => RepoStateEvent::GitChanged {
                project_id,
                generation,
            },
            None => RepoStateEvent::GitUnavailable { project_id },
        });
        if rerun.is_none() {
            return;
        }
    }
}

type RootPairs = Vec<(String, Result<Workspace, String>)>;
type ExtraStamps = (Vec<(PathBuf, u64)>, Vec<(PathBuf, Option<SystemTime>)>);
type ComputedGit = (
    ProjectRepositoryStatus,
    Vec<(String, u64)>,
    ExtraStamps,
    u64,
    u64,
);

async fn compute(inner: &Arc<Inner>, project_id: &str) -> Option<ComputedGit> {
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
    let status = sage_git::project_status(pairs).await;
    let parent_mtimes = raw_parent_mtimes
        .into_iter()
        .filter(|(rid, _, _)| {
            status
                .roots
                .iter()
                .any(|r| r.root_id == *rid && r.state == "notRepository" && r.message.is_none())
        })
        .map(|(_, path, mtime)| (path, mtime))
        .collect();
    Some((
        status,
        stamps,
        (child_stamps, parent_mtimes),
        ref_stamp,
        stash_stamp,
    ))
}
