//! Serialized, deduplicating off-UI-thread writer for `WorkbenchLayout` SQLite persistence (`#1443`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, Once};
use std::time::{Duration, Instant};

use sage_core::sync::lock;
use sage_domain::chat::WorkbenchLayout;

use crate::runtime::BackendRuntime;

const MAX_PENDING_STORES: usize = 16;

static REGISTER_QUIT_FLUSH: Once = Once::new();
static COMMITTED_WRITES: AtomicU64 = AtomicU64::new(0);
static DEDUPED_WRITES: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct QueueState {
    pending: HashMap<PathBuf, (BackendRuntime, WorkbenchLayout)>,
    last_committed: HashMap<PathBuf, WorkbenchLayout>,
    in_flight: Option<PathBuf>,
    running: bool,
}

static LAYOUT_QUEUE: LazyLock<(Mutex<QueueState>, Condvar)> =
    LazyLock::new(|| (Mutex::new(QueueState::default()), Condvar::new()));

fn write_layout(key: &Path, runtime: &BackendRuntime, layout: WorkbenchLayout) {
    if let Err(err) = runtime.settings().set_workbench_layout(layout) {
        tracing::warn!(%err, "failed to persist workbench layout");
        return;
    }
    COMMITTED_WRITES.fetch_add(1, Ordering::Relaxed);
    let mut state = lock(&LAYOUT_QUEUE.0);
    if state.last_committed.len() >= MAX_PENDING_STORES * 2
        && !state.last_committed.contains_key(key)
    {
        state.last_committed.clear();
    }
    state.last_committed.insert(key.to_path_buf(), layout);
}

pub(super) fn enqueue_layout(runtime: BackendRuntime, layout: WorkbenchLayout) {
    REGISTER_QUIT_FLUSH.call_once(|| {
        BackendRuntime::register_layout_quit_flush(flush_all_pending);
    });
    let key = runtime.browser_profile_dir();
    let mut state = lock(&LAYOUT_QUEUE.0);
    if let Some((_, pending_layout)) = state.pending.get(&key) {
        if *pending_layout == layout {
            DEDUPED_WRITES.fetch_add(1, Ordering::Relaxed);
            return;
        }
    } else if state.in_flight.as_deref() != Some(key.as_path())
        && state.last_committed.get(&key) == Some(&layout)
    {
        DEDUPED_WRITES.fetch_add(1, Ordering::Relaxed);
        return;
    }
    if !state.pending.contains_key(&key) && state.pending.len() >= MAX_PENDING_STORES {
        drop(state);
        return write_layout(&key, &runtime, layout);
    }
    state.pending.insert(key, (runtime, layout));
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
            let mut state = lock(&LAYOUT_QUEUE.0);
            state.in_flight = None;
            let Some(key) = state.pending.keys().next().cloned() else {
                state.running = false;
                LAYOUT_QUEUE.1.notify_all();
                return;
            };
            state.in_flight = Some(key.clone());
            LAYOUT_QUEUE.1.notify_all();
            state.pending.remove(&key).map(|pair| (key, pair))
        };
        if let Some((key, (runtime, layout))) = next {
            write_layout(&key, &runtime, layout);
        }
    }
}

/// Waits up to 2 s for any queued or in-flight layout write for `key` to commit (`PBP-1`).
pub(super) fn flush_for(key: &Path) {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut state = lock(&LAYOUT_QUEUE.0);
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

/// Flushes every queued or in-flight layout write before closing SQLite databases on quit (`#1443`).
pub(crate) fn flush_all_pending() {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut state = lock(&LAYOUT_QUEUE.0);
    while !state.pending.is_empty() || state.in_flight.is_some() {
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

pub fn layout_persist_stats() -> (u64, u64) {
    (
        COMMITTED_WRITES.load(Ordering::Relaxed),
        DEDUPED_WRITES.load(Ordering::Relaxed),
    )
}
