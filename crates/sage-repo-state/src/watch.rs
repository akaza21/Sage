//! Binds `sage-workspace-notify` to the projects a surface shows, so
//! commits, checkouts and edits made outside Sage invalidate snapshots.
//! Up to `MAX_KEPT_WATCHES` healthy watches stay warm across A->B->A switches
//! so `PathIndex` keeps LRU hits while background watches keep it invalidated.

use sage_core::sync::lock;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use sage_workspace_notify::{
    WorkspaceNotifyBatch, apply_unwatch_if_generation, is_watch_active, is_watch_complete, reject,
    watch_workspace_notify,
};
use serde_json::json;
use tokio::sync::broadcast;

use crate::{
    Inner, RefreshReason, RepoStateEvent, RepoStateService,
    files_on_disk::{FilesOnDisk, OnDisk},
    watch_tracker::{
        WatchDirtyDirs, WatchTracker, batch_is_git_relevant, is_ignore_or_repo_rule,
        is_sage_atomic_temp,
    },
};

/// The `sage-workspace-notify` root cap.
const MAX_WATCHED_ROOTS: usize = 8;
const MAX_KEPT_WATCHES: usize = 4;

#[derive(Default)]
struct Slot {
    /// The project the UI asked to watch.
    desired: Option<String>,
    /// Active watches in LRU order (most recently focused at the back).
    active: Vec<(String, u32)>,
}

#[derive(Default)]
pub(crate) struct WatchState {
    slot: Mutex<Slot>,
    on_disk: OnDisk,
    leaves_git_alone: AtomicBool,
    tracker: WatchTracker,
}

impl WatchState {
    fn lock(&self) -> std::sync::MutexGuard<'_, Slot> {
        lock(&self.slot)
    }

    pub(crate) fn is_watching_complete(&self, project_id: &str) -> bool {
        let generation = {
            let slot = self.lock();
            slot.active
                .iter()
                .find(|(id, _)| id == project_id)
                .map(|(_, generation)| *generation)
        };
        generation.is_some_and(|generation| is_watch_complete(project_id, generation))
    }

    pub(crate) fn git_watch_generation(&self, project_id: &str) -> Option<u64> {
        if !self.is_watching_complete(project_id) {
            return None;
        }
        self.tracker.git_gen(project_id)
    }

    pub(crate) fn explorer_dir_generation(&self, project_id: &str) -> Option<u64> {
        if !self.is_watching_complete(project_id) {
            return None;
        }
        self.tracker.explorer_gen(project_id)
    }

    pub(crate) fn stop(&self) {
        let watches = {
            let mut slot = self.lock();
            slot.desired = None;
            std::mem::take(&mut slot.active)
        };
        for (project_id, generation) in watches {
            let _ = apply_unwatch_if_generation(&project_id, generation);
        }
        self.tracker.clear_all();
    }
}

impl RepoStateService {
    /// Watches `project_id` (or nothing) for outside changes. Idempotent.
    pub fn watch_project(&self, project_id: Option<&str>) {
        let inner = self.inner();
        let mut unwatch_list = Vec::new();
        let mut invalidate_list = Vec::new();
        let spawn_target = {
            let mut slot = inner.watch.lock();
            if slot.desired.as_deref() == project_id {
                return;
            }
            let prev_desired = slot.desired.take();
            slot.desired = project_id.map(str::to_owned);
            if let Some(prev) = prev_desired
                && !slot.active.iter().any(|(id, _)| id == &prev)
            {
                invalidate_list.push(prev);
            }
            match project_id {
                None => {
                    unwatch_list = std::mem::take(&mut slot.active);
                    None
                }
                Some(pid) => {
                    if let Some(pos) = slot.active.iter().position(|(id, _)| id == pid) {
                        let (id, generation) = slot.active.remove(pos);
                        if is_watch_active(&id, generation) {
                            slot.active.push((id, generation));
                            drop(slot);
                            sage_workspace::path_index::focus_project(pid);
                            return;
                        }
                        invalidate_list.push(id);
                    }
                    while slot.active.len() >= MAX_KEPT_WATCHES {
                        unwatch_list.push(slot.active.remove(0));
                    }
                    Some(pid.to_owned())
                }
            }
        };
        for stale in invalidate_list {
            sage_workspace::path_index::set_watched(&stale, false);
            sage_workspace::path_index::invalidate_project(&stale);
            inner.watch.tracker.clear_project(&stale);
        }
        for (stale, generation) in unwatch_list {
            let _ = apply_unwatch_if_generation(&stale, generation);
            inner.watch.tracker.clear_project(&stale);
        }
        if let Some(project_id) = spawn_target {
            let weak = Arc::downgrade(inner);
            inner
                .runtime
                .spawn_blocking(move || start(weak, project_id));
        }
    }

    /// True when `project_id` has an active, complete (non-truncated) workspace watcher.
    pub fn is_watching_complete(&self, project_id: &str) -> bool {
        self.inner().watch.is_watching_complete(project_id)
    }

    /// Monotone Git watch generation for `project_id` when its watcher is complete.
    pub fn git_watch_generation(&self, project_id: &str) -> Option<u64> {
        self.inner().watch.git_watch_generation(project_id)
    }

    /// Monotone Explorer directory generation for `project_id` when its watcher is complete.
    pub fn explorer_dir_generation(&self, project_id: &str) -> Option<u64> {
        self.inner().watch.explorer_dir_generation(project_id)
    }

    /// With `refreshes` off, outside changes are only reported and Git is not read.
    pub fn refresh_git_on_file_changes(&self, refreshes: bool) {
        let watch = &self.inner().watch;
        let left_alone = watch.leaves_git_alone.swap(!refreshes, Ordering::Relaxed);
        if let Some(project_id) = self.watched_project().filter(|_| left_alone && refreshes) {
            self.refresh(&project_id, RefreshReason::FileWatch);
        }
    }

    pub fn subscribe_files(&self) -> broadcast::Receiver<FilesOnDisk> {
        self.inner().watch.on_disk.subscribe()
    }

    /// The project currently asked to be watched, if any.
    pub fn watched_project(&self) -> Option<String> {
        self.inner().watch.lock().desired.clone()
    }

    /// True when watcher notices recorded dirty Explorer directories for `project_id`.
    pub fn has_dirty_explorer_dirs(&self, project_id: &str) -> bool {
        self.inner()
            .watch
            .tracker
            .has_dirty_explorer_dirs(project_id)
    }

    /// Returns and clears the dirty Explorer directories recorded for `project_id`.
    pub fn take_dirty_explorer_dirs(&self, project_id: &str) -> WatchDirtyDirs {
        self.inner()
            .watch
            .tracker
            .take_dirty_explorer_dirs(project_id)
    }

    /// Stops this service's active watch and drains all `sage-workspace-notify` watchers.
    pub fn shutdown_watches(&self) {
        self.inner().watch.stop();
        sage_workspace_notify::cancel_all_workspace_watches();
    }
}

fn start(weak: Weak<Inner>, project_id: String) {
    let Some(inner) = weak.upgrade() else {
        return;
    };
    let Ok(roots) = (inner.roots)(&project_id) else {
        sage_workspace::path_index::set_watched(&project_id, false);
        sage_workspace::path_index::invalidate_project(&project_id);
        return;
    };
    let roots: Vec<(String, PathBuf)> = roots
        .into_iter()
        .filter(|root| root.path.is_dir())
        .take(MAX_WATCHED_ROOTS)
        .map(|root| (root.root_id, root.path))
        .collect();
    if roots.is_empty() {
        sage_workspace::path_index::set_watched(&project_id, false);
        sage_workspace::path_index::invalidate_project(&project_id);
        return;
    }
    let bind = json!({
        "stamp": { "projectId": project_id, "projectGeneration": 1, "transitionEpoch": 1 },
        "roots": roots.iter().map(|(id, _)| json!({ "rootId": id })).collect::<Vec<_>>(),
    });
    let resolve = |_: &str, ids: &BTreeSet<String>| {
        let paths: Vec<(String, PathBuf)> = roots
            .iter()
            .filter(|(id, _)| ids.contains(id))
            .cloned()
            .collect();
        if paths.is_empty() {
            Err(reject("notify-substituted"))
        } else {
            Ok(paths)
        }
    };
    let (target, told_roots) = (project_id.clone(), roots.clone());
    let sink = Weak::clone(&weak);
    let emit = Arc::new(move |batch: WorkspaceNotifyBatch| {
        let Some(inner) = sink.upgrade() else {
            return;
        };
        apply_watch_batch_to_workspace_caches(&target, &told_roots, &batch);
        let relevant = batch_is_git_relevant(&batch);
        if relevant {
            inner.watch.tracker.bump_git_gen(&target);
        }
        let explorer_changed = inner.watch.tracker.record_batch(&target, &batch);
        if explorer_changed {
            inner.watch.tracker.bump_explorer_gen(&target);
        }
        inner.watch.on_disk.tell(&told_roots, &batch);
        if inner.watch.lock().desired.as_deref() != Some(target.as_str()) {
            return;
        }
        let listing_batch = !batch.notices.is_empty()
            && batch.notices.iter().any(|n| n.git_relevant == Some(false));
        if relevant {
            if inner.watch.leaves_git_alone.load(Ordering::Relaxed) {
                inner.emit(RepoStateEvent::FilesChanged {
                    project_id: target.clone(),
                });
            } else {
                RepoStateService { inner }.refresh(&target, RefreshReason::FileWatch);
            }
        } else if listing_batch && inner.watch.tracker.has_dirty_explorer_dirs(&target) {
            inner.emit(RepoStateEvent::FilesChanged {
                project_id: target.clone(),
            });
        }
    });
    match watch_workspace_notify(&bind, resolve, emit) {
        Ok(generation) => {
            let mut evict = Vec::new();
            let keep = {
                let mut slot = inner.watch.lock();
                if slot.desired.as_deref() == Some(project_id.as_str()) {
                    slot.active.retain(|(id, _)| id != &project_id);
                    while slot.active.len() >= MAX_KEPT_WATCHES {
                        evict.push(slot.active.remove(0));
                    }
                    slot.active.push((project_id.clone(), generation));
                    true
                } else {
                    false
                }
            };
            for (stale, generation) in evict {
                let _ = apply_unwatch_if_generation(&stale, generation);
                inner.watch.tracker.clear_project(&stale);
            }
            if keep {
                inner.watch.tracker.bump_git_gen(&project_id);
                inner.watch.tracker.bump_explorer_gen(&project_id);
            } else {
                let _ = apply_unwatch_if_generation(&project_id, generation);
            }
        }
        Err(error) => {
            tracing::debug!(code = error.code(), "repository watch unavailable");
            sage_workspace::path_index::set_watched(&project_id, false);
            sage_workspace::path_index::invalidate_project(&project_id);
        }
    }
}

fn apply_watch_batch_to_workspace_caches(
    project_id: &str,
    roots: &[(String, PathBuf)],
    batch: &WorkspaceNotifyBatch,
) {
    if batch.notices.iter().any(|n| n.kind == "resync") {
        sage_workspace::path_index::invalidate_project(project_id);
        return;
    }
    let mut paths_by_root: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut root_dirty: BTreeSet<&str> = BTreeSet::new();
    let mut ignored_dirs_by_root: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for notice in &batch.notices {
        if is_ignore_or_repo_rule(&notice.relative_path) {
            paths_by_root
                .entry(notice.root_id.as_str())
                .or_default()
                .push(notice.relative_path.clone());
            continue;
        }
        match notice.kind.as_str() {
            "created" | "deleted" => {
                if is_sage_atomic_temp(&notice.relative_path) {
                    continue;
                }
                if notice.relative_path.is_empty() {
                    root_dirty.insert(notice.root_id.as_str());
                } else {
                    paths_by_root
                        .entry(notice.root_id.as_str())
                        .or_default()
                        .push(notice.relative_path.clone());
                }
            }
            "ignored" => {
                let dirs = ignored_dirs_by_root
                    .entry(notice.root_id.as_str())
                    .or_default();
                dirs.push(notice.relative_path.clone());
                dirs.push(
                    notice
                        .relative_path
                        .rsplit_once('/')
                        .map_or_else(String::new, |(parent, _)| parent.to_owned()),
                );
            }
            _ => {}
        }
    }
    for (root_id, dirs) in ignored_dirs_by_root {
        sage_workspace::dir_cache::invalidate_dirs(project_id, root_id, &dirs);
    }
    for (root_id, paths) in paths_by_root {
        let root_path = roots
            .iter()
            .find(|(id, _)| id == root_id)
            .map(|(_, path)| path.as_path());
        let has_symlink = root_path.is_some_and(|root| {
            paths.len() <= sage_workspace::path_index::MAX_TARGETED_PATCH_DIRS
                && paths.iter().any(|rel| {
                    std::fs::symlink_metadata(root.join(rel))
                        .is_ok_and(|meta| meta.file_type().is_symlink())
                })
        });
        let outcome = sage_workspace::path_index::notify_paths_changed(
            project_id,
            root_id,
            &paths,
            has_symlink,
        );
        if matches!(
            outcome,
            sage_workspace::path_index::PatchOutcome::Invalidated
        ) {
            return;
        }
    }
    for root_id in root_dirty {
        let outcome =
            sage_workspace::path_index::patch_dirty_dirs(project_id, root_id, &[String::new()]);
        if matches!(
            outcome,
            sage_workspace::path_index::PatchOutcome::Invalidated
        ) {
            return;
        }
    }
}
