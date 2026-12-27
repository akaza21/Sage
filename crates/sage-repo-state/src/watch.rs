//! Binds `sage-workspace-notify` to the projects a surface shows, so
//! commits, checkouts and edits made outside Sage invalidate snapshots.
//! Up to `MAX_KEPT_WATCHES` healthy watches stay warm across A->B->A switches
//! so `PathIndex` keeps LRU hits while background watches keep it invalidated.

use sage_core::sync::lock;
use std::{
    collections::{BTreeSet, HashMap},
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

use crate::files_on_disk::{FilesOnDisk, OnDisk};
use crate::{Inner, RefreshReason, RepoStateEvent, RepoStateService};

/// The `sage-workspace-notify` root cap.
const MAX_WATCHED_ROOTS: usize = 8;
const MAX_DIRTY_EXPLORER_DIRS: usize = 64;
const MAX_DIRTY_PROJECTS: usize = 8;
const MAX_KEPT_WATCHES: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchDirtyDirs {
    None,
    FullResync,
    Dirs(BTreeSet<(String, String)>),
}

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
    dirty_explorer: Mutex<HashMap<String, WatchDirtyDirs>>,
}

impl WatchState {
    fn lock(&self) -> std::sync::MutexGuard<'_, Slot> {
        lock(&self.slot)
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
        lock(&self.dirty_explorer).clear();
    }

    fn record_batch(&self, project_id: &str, batch: &WorkspaceNotifyBatch) {
        let mut dirty = lock(&self.dirty_explorer);
        if !dirty.contains_key(project_id) && dirty.len() >= MAX_DIRTY_PROJECTS {
            dirty.clear();
        }
        let entry = dirty
            .entry(project_id.to_owned())
            .or_insert(WatchDirtyDirs::None);
        for notice in &batch.notices {
            if matches!(entry, WatchDirtyDirs::FullResync) {
                break;
            }
            if is_gitignore(&notice.relative_path) {
                *entry = WatchDirtyDirs::FullResync;
                break;
            }
            match notice.kind.as_str() {
                "resync" => *entry = WatchDirtyDirs::FullResync,
                "created" | "deleted" => {
                    push_dirty_dir(
                        entry,
                        notice.root_id.clone(),
                        parent_dir(&notice.relative_path),
                    );
                    push_dirty_dir(entry, notice.root_id.clone(), notice.relative_path.clone());
                }
                "ignored" => {
                    push_dirty_dir(entry, notice.root_id.clone(), notice.relative_path.clone());
                    push_dirty_dir(
                        entry,
                        notice.root_id.clone(),
                        parent_dir(&notice.relative_path),
                    );
                }
                _ => {}
            }
        }
    }

    pub(crate) fn has_dirty_explorer_dirs(&self, project_id: &str) -> bool {
        !matches!(
            lock(&self.dirty_explorer).get(project_id),
            None | Some(WatchDirtyDirs::None)
        )
    }

    fn take_dirty_explorer_dirs(&self, project_id: &str) -> WatchDirtyDirs {
        lock(&self.dirty_explorer)
            .remove(project_id)
            .unwrap_or(WatchDirtyDirs::None)
    }
}

fn push_dirty_dir(slot: &mut WatchDirtyDirs, root_id: String, rel_dir: String) {
    match slot {
        WatchDirtyDirs::FullResync => {}
        WatchDirtyDirs::None => {
            let mut dirs = BTreeSet::new();
            dirs.insert((root_id, rel_dir));
            *slot = WatchDirtyDirs::Dirs(dirs);
        }
        WatchDirtyDirs::Dirs(dirs) => {
            if dirs.len() >= MAX_DIRTY_EXPLORER_DIRS
                && !dirs.contains(&(root_id.clone(), rel_dir.clone()))
            {
                *slot = WatchDirtyDirs::FullResync;
            } else {
                dirs.insert((root_id, rel_dir));
            }
        }
    }
}

fn parent_dir(relative_path: &str) -> String {
    relative_path
        .rsplit_once('/')
        .map_or_else(String::new, |(parent, _)| parent.to_owned())
}

fn is_gitignore(relative_path: &str) -> bool {
    relative_path.rsplit('/').next().is_some_and(|name| {
        if cfg!(windows) {
            name.eq_ignore_ascii_case(".gitignore")
        } else {
            name == ".gitignore"
        }
    })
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
            lock(&inner.watch.dirty_explorer).remove(&stale);
        }
        for (stale, generation) in unwatch_list {
            let _ = apply_unwatch_if_generation(&stale, generation);
            lock(&inner.watch.dirty_explorer).remove(&stale);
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
        let generation = {
            let slot = self.inner().watch.lock();
            slot.active
                .iter()
                .find(|(id, _)| id == project_id)
                .map(|(_, generation)| *generation)
        };
        generation.is_some_and(|generation| is_watch_complete(project_id, generation))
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
        self.inner().watch.has_dirty_explorer_dirs(project_id)
    }

    /// Returns and clears the dirty Explorer directories recorded for `project_id`.
    pub fn take_dirty_explorer_dirs(&self, project_id: &str) -> WatchDirtyDirs {
        self.inner().watch.take_dirty_explorer_dirs(project_id)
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
        if batch
            .notices
            .iter()
            .any(|n| matches!(n.kind.as_str(), "created" | "deleted" | "resync"))
        {
            sage_workspace::path_index::invalidate_project(&target);
        }
        inner.watch.on_disk.tell(&told_roots, &batch);
        if inner.watch.lock().desired.as_deref() != Some(target.as_str()) {
            return;
        }
        inner.watch.record_batch(&target, &batch);
        let relevant = batch.notices.iter().any(|n| n.git_relevant != Some(false));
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
        } else if listing_batch && inner.watch.has_dirty_explorer_dirs(&target) {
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
                lock(&inner.watch.dirty_explorer).remove(&stale);
            }
            if !keep {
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
