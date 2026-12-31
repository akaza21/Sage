//! Per-project Git status snapshots. Requests for one project coalesce: while
//! a run is queued every request joins it; while it runs, requests collapse
//! into exactly one follow-up run. Every stored snapshot takes the next value
//! of one global, monotone generation, so a consumer can always drop an
//! older snapshot.

use sage_core::sync::lock;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use sage_domain::repository::ProjectRepositoryStatus;
use tokio::{sync::watch, time::Instant};

pub use crate::git_compute::{ProjectRepoSnapshot, RefreshReason};
use crate::{
    BranchHint, Inner, RepoStateEvent, RepoStateService, branch_hint,
    git_compute::{self, Due, SnapshotStamps},
};

/// Matches `sage-git`'s status cache (`MAX_CACHED_REPOS`).
const MAX_PROJECTS: usize = 32;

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
        self.snapshot(project_id).map(|snap| snap.stamps.ref_stamp)
    }

    /// Combined `refs/stash` stamp of `project_id`'s latest snapshot.
    pub fn stash_stamp(&self, project_id: &str) -> Option<u64> {
        self.snapshot(project_id)
            .map(|snap| snap.stamps.stash_stamp)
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

    /// Refreshes only when a root's `change_stamp` or watcher Git generation
    /// moved since the last snapshot (a spawn-free check). Returns whether a refresh ran.
    pub async fn revalidate(&self, project_id: &str) -> bool {
        let inner = Arc::clone(self.inner());
        let id = project_id.to_owned();
        let cur_watch_gen = inner.watch.git_watch_generation(&id);
        let changed = tokio::task::spawn_blocking(move || {
            let Some(snapshot) = inner.git.snapshot(&id) else {
                return true;
            };
            if snapshot.has_unavailable_root() {
                return true;
            }
            if let Some(cur_gen) = cur_watch_gen
                && snapshot.watch_git_gen != Some(cur_gen)
            {
                return true;
            }
            git_compute::stamps_unchanged_sync(&inner, &id, &snapshot.stamps) == Some(false)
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

fn store_snapshot(
    inner: &Inner,
    entry: &mut Entry,
    project_id: &str,
    status: ProjectRepositoryStatus,
    stamps: SnapshotStamps,
    watch_git_gen: Option<u64>,
) -> u64 {
    let generation = inner.git.generation.fetch_add(1, Ordering::AcqRel) + 1;
    entry.snapshot = Some(Arc::new(ProjectRepoSnapshot {
        project_id: project_id.to_owned(),
        generation,
        status,
        stamps,
        watch_git_gen,
    }));
    generation
}

fn finish_run(
    inner: &Inner,
    project_id: &str,
    update: Option<(ProjectRepositoryStatus, SnapshotStamps, Option<u64>)>,
    discard_if_rerun: bool,
) -> (Option<u64>, Option<Due>) {
    let mut entries = inner.git.lock();
    let Some(entry) = entries.get_mut(project_id) else {
        return (None, None);
    };
    let rerun = match entry.phase {
        Phase::Running { rerun } => rerun,
        _ => None,
    };
    let generation = match update {
        Some((status, stamps, watch_git_gen)) if !(discard_if_rerun && rerun.is_some()) => Some(
            store_snapshot(inner, entry, project_id, status, stamps, watch_git_gen),
        ),
        _ => None,
    };
    entry.runs.send_modify(|done| *done += 1);
    entry.phase = rerun.map_or(Phase::Idle, Phase::Queued);
    (generation, rerun)
}

async fn run(inner: Arc<Inner>, project_id: String) {
    let mut held = inner.git.held.subscribe();
    loop {
        wait_until_due(&inner, &project_id).await;
        let _ = held.wait_for(|held| !held.contains_key(&project_id)).await;
        let (force_git, existing_snapshot) = {
            let mut entries = inner.git.lock();
            let Some(entry) = entries.get_mut(&project_id) else {
                return;
            };
            let force_git = match entry.phase {
                Phase::Queued(due) => due.force_git,
                _ => true,
            };
            entry.phase = Phase::Running { rerun: None };
            (force_git, entry.snapshot.clone())
        };

        let pre_watch_gen = inner.watch.git_watch_generation(&project_id);
        if !force_git
            && let Some(cur_gen) = pre_watch_gen
            && let Some(snap) = existing_snapshot.as_ref()
            && snap.watch_git_gen == Some(cur_gen)
            && !snap.has_unavailable_root()
            && git_compute::stamps_unchanged(&inner, &project_id, snap.stamps.clone()).await
            && inner.watch.git_watch_generation(&project_id) == Some(cur_gen)
        {
            if finish_run(&inner, &project_id, None, false).1.is_none() {
                return;
            }
            continue;
        }

        let Some(computed) = git_compute::compute_staged(&inner, &project_id).await else {
            let (_, rerun) = finish_run(&inner, &project_id, None, false);
            inner.emit(RepoStateEvent::GitUnavailable {
                project_id: project_id.clone(),
            });
            if rerun.is_none() {
                return;
            }
            continue;
        };

        if !computed.staged.has_deferred() {
            let (generation, rerun) = finish_run(
                &inner,
                &project_id,
                Some((computed.staged.status, computed.stamps, pre_watch_gen)),
                false,
            );
            if let Some(generation) = generation {
                inner.emit(RepoStateEvent::GitChanged {
                    project_id: project_id.clone(),
                    generation,
                });
            }
            if rerun.is_none() {
                return;
            }
            continue;
        }

        let fast_status = computed.staged.status.clone();
        let (gen1, superseded) = {
            let mut entries = inner.git.lock();
            let Some(entry) = entries.get_mut(&project_id) else {
                return;
            };
            let generation = store_snapshot(
                &inner,
                entry,
                &project_id,
                computed.staged.status,
                computed.stamps.clone(),
                pre_watch_gen,
            );
            (
                generation,
                matches!(entry.phase, Phase::Running { rerun: Some(_) }),
            )
        };
        inner.emit(RepoStateEvent::GitChanged {
            project_id: project_id.clone(),
            generation: gen1,
        });
        if superseded {
            if finish_run(&inner, &project_id, None, false).1.is_none() {
                return;
            }
            continue;
        }

        let enriched =
            sage_git::complete_project_deferred_status(fast_status, computed.staged.deferred).await;
        let (gen2, rerun) = finish_run(
            &inner,
            &project_id,
            Some((enriched, computed.stamps, pre_watch_gen)),
            true,
        );
        if let Some(generation) = gen2 {
            inner.emit(RepoStateEvent::GitChanged {
                project_id: project_id.clone(),
                generation,
            });
        }
        if rerun.is_none() {
            return;
        }
    }
}
