//! Binds `sage-workspace-notify` to the one project a surface shows, so
//! commits, checkouts and edits made outside Sage invalidate its snapshot.
//! At most one project is watched; switching projects stops the old watch.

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
    WorkspaceNotifyBatch, apply_unwatch_if_generation, reject, watch_workspace_notify,
};
use serde_json::json;

use crate::{Inner, RefreshReason, RepoStateEvent, RepoStateService};

/// The `sage-workspace-notify` root cap.
const MAX_WATCHED_ROOTS: usize = 8;
const MAX_DIRTY_EXPLORER_DIRS: usize = 64;
const MAX_DIRTY_PROJECTS: usize = 8;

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
    /// The bound watch and its generation.
    active: Option<(String, u32)>,
}

#[derive(Default)]
pub(crate) struct WatchState {
    slot: Mutex<Slot>,
    leaves_git_alone: AtomicBool,
    dirty_explorer: Mutex<HashMap<String, WatchDirtyDirs>>,
}

impl WatchState {
    fn lock(&self) -> std::sync::MutexGuard<'_, Slot> {
        lock(&self.slot)
    }

    pub(crate) fn stop(&self) {
        let mut slot = self.lock();
        slot.desired = None;
        if let Some((project_id, generation)) = slot.active.take() {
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
            match notice.kind.as_str() {
                "resync" => *entry = WatchDirtyDirs::FullResync,
                "created" | "deleted" => {
                    push_dirty_dir(
                        entry,
                        notice.root_id.clone(),
                        parent_dir(&notice.relative_path),
                    );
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

impl RepoStateService {
    /// Watches `project_id` (or nothing) for outside changes. Idempotent.
    pub fn watch_project(&self, project_id: Option<&str>) {
        let inner = self.inner();
        let previous_desired = {
            let mut slot = inner.watch.lock();
            if slot.desired.as_deref() == project_id {
                return;
            }
            let prev_desired = slot.desired.take();
            slot.desired = project_id.map(str::to_owned);
            if let Some((stale, generation)) = slot.active.take() {
                let _ = apply_unwatch_if_generation(&stale, generation);
                lock(&inner.watch.dirty_explorer).remove(&stale);
                None
            } else {
                prev_desired
            }
        };
        if let Some(stale) = previous_desired {
            sage_workspace::path_index::invalidate_project(&stale);
            lock(&inner.watch.dirty_explorer).remove(&stale);
        }
        if let Some(project_id) = project_id.map(str::to_owned) {
            let weak = Arc::downgrade(inner);
            inner
                .runtime
                .spawn_blocking(move || start(weak, project_id));
        }
    }

    /// With `refreshes` off, outside changes are only reported and Git is not read.
    pub fn refresh_git_on_file_changes(&self, refreshes: bool) {
        let watch = &self.inner().watch;
        let left_alone = watch.leaves_git_alone.swap(!refreshes, Ordering::Relaxed);
        if let Some(project_id) = self.watched_project().filter(|_| left_alone && refreshes) {
            self.refresh(&project_id, RefreshReason::FileWatch);
        }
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
        return;
    };
    let roots: Vec<(String, PathBuf)> = roots
        .into_iter()
        .filter(|root| root.path.is_dir())
        .take(MAX_WATCHED_ROOTS)
        .map(|root| (root.root_id, root.path))
        .collect();
    if roots.is_empty() {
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
    let target = project_id.clone();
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
            let mut slot = inner.watch.lock();
            if slot.desired.as_deref() == Some(project_id.as_str()) {
                slot.active = Some((project_id, generation));
            } else {
                let _ = apply_unwatch_if_generation(&project_id, generation);
            }
        }
        Err(error) => tracing::debug!(code = error.code(), "repository watch unavailable"),
    }
}
