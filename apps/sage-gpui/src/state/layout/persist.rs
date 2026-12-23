//! Serialized, coalescing off-UI-thread writer for the `WorkbenchLayout` and unsent composer text (`T1.4`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};

use sage_domain::chat::WorkbenchLayout;

use crate::runtime::BackendRuntime;

const MAX_PENDING_STORES: usize = 16;

#[derive(Default)]
struct PendingWrite {
    layout: Option<WorkbenchLayout>,
    drafts: Option<HashMap<String, String>>,
}

impl PendingWrite {
    fn commit(self, runtime: &BackendRuntime) {
        let settings = runtime.settings();
        if let Some(Err(err)) = self.layout.map(|l| settings.set_workbench_layout(l)) {
            tracing::warn!(%err, "failed to persist workbench layout");
        }
        if let Some(Err(err)) = self.drafts.map(|d| settings.set_composer_drafts(&d)) {
            tracing::warn!(%err, "failed to persist unsent composer text");
        }
    }
}

#[derive(Default)]
struct QueueState {
    pending: HashMap<PathBuf, (BackendRuntime, PendingWrite)>,
    in_flight: Option<PathBuf>,
    running: bool,
}

static LAYOUT_QUEUE: LazyLock<(Mutex<QueueState>, Condvar)> =
    LazyLock::new(|| (Mutex::new(QueueState::default()), Condvar::new()));

pub(super) fn enqueue_layout(runtime: BackendRuntime, layout: WorkbenchLayout) {
    enqueue(runtime, |write| write.layout = Some(layout));
}

pub(in crate::state) fn enqueue_drafts(runtime: BackendRuntime, drafts: HashMap<String, String>) {
    enqueue(runtime, |write| write.drafts = Some(drafts));
}

fn enqueue(runtime: BackendRuntime, change: impl FnOnce(&mut PendingWrite)) {
    let key = runtime.browser_profile_dir();
    let mut state = LAYOUT_QUEUE.0.lock().unwrap_or_else(|p| p.into_inner());
    if !state.pending.contains_key(&key) && state.pending.len() >= MAX_PENDING_STORES {
        drop(state);
        let mut write = PendingWrite::default();
        change(&mut write);
        return write.commit(&runtime);
    }
    change(
        &mut state
            .pending
            .entry(key)
            .or_insert_with(|| (runtime, PendingWrite::default()))
            .1,
    );
    if state.running {
        return;
    }
    state.running = true;
    drop(state);
    if std::thread::Builder::new()
        .name("sage-layout-persist".into())
        .spawn(drain_loop)
        .is_err()
    {
        drain_loop();
    }
}

fn drain_loop() {
    loop {
        let next = {
            let mut state = LAYOUT_QUEUE.0.lock().unwrap_or_else(|p| p.into_inner());
            state.in_flight = None;
            let Some(key) = state.pending.keys().next().cloned() else {
                state.running = false;
                LAYOUT_QUEUE.1.notify_all();
                return;
            };
            state.in_flight = Some(key.clone());
            LAYOUT_QUEUE.1.notify_all();
            state.pending.remove(&key)
        };
        if let Some((runtime, write)) = next {
            write.commit(&runtime);
        }
    }
}

/// Waits up to 2 s for any queued or in-flight write for `key` to commit (`PBP-1`).
pub(in crate::state) fn flush_for(key: &Path) {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut state = LAYOUT_QUEUE.0.lock().unwrap_or_else(|p| p.into_inner());
    while state.pending.contains_key(key) || state.in_flight.as_deref() == Some(key) {
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        state = LAYOUT_QUEUE
            .1
            .wait_timeout(state, rem)
            .unwrap_or_else(|p| p.into_inner())
            .0;
    }
}
