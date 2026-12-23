//! Binds `sage-workspace-notify` to the one project a surface shows, so
//! commits, checkouts and edits made outside Sage invalidate its snapshot.
//! At most one project is watched; switching projects stops the old watch.

use std::{
    collections::BTreeSet,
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
}

impl WatchState {
    fn lock(&self) -> std::sync::MutexGuard<'_, Slot> {
        self.slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn stop(&self) {
        let mut slot = self.lock();
        slot.desired = None;
        if let Some((project_id, generation)) = slot.active.take() {
            let _ = apply_unwatch_if_generation(&project_id, generation);
        }
    }
}

impl RepoStateService {
    /// Watches `project_id` (or nothing) for outside changes. Idempotent.
    pub fn watch_project(&self, project_id: Option<&str>) {
        let inner = self.inner();
        {
            let mut slot = inner.watch.lock();
            if slot.desired.as_deref() == project_id {
                return;
            }
            slot.desired = project_id.map(str::to_owned);
            if let Some((stale, generation)) = slot.active.take() {
                let _ = apply_unwatch_if_generation(&stale, generation);
            }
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
        .filter(|root| root.path.join(".git").exists())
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
        let relevant = batch.notices.iter().any(|n| n.git_relevant != Some(false));
        if let (true, Some(inner)) = (relevant, sink.upgrade()) {
            if inner.watch.leaves_git_alone.load(Ordering::Relaxed) {
                inner.emit(RepoStateEvent::FilesChanged {
                    project_id: target.clone(),
                });
            } else {
                RepoStateService { inner }.refresh(&target, RefreshReason::FileWatch);
            }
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
