//! Process-wide single-flight download deduplication with waiter-safe cancellation (#1441).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use crate::download_http::VoiceDownloadProgress;

const CANCEL_POLL: Duration = Duration::from_millis(40);
const CANCELLED: &str = "Download cancelled.";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct GateKey {
    root: PathBuf,
    asset: String,
}

#[derive(Default)]
struct AssetState {
    latest_progress: Option<VoiceDownloadProgress>,
    progress_seq: u64,
    result: Option<Result<(), String>>,
}

struct InFlightAsset {
    waiters: AtomicUsize,
    shared_cancel: Arc<AtomicBool>,
    state: Mutex<AssetState>,
    condvar: Condvar,
}

impl InFlightAsset {
    fn new() -> Self {
        Self {
            waiters: AtomicUsize::new(1),
            shared_cancel: Arc::new(AtomicBool::new(false)),
            state: Mutex::new(AssetState::default()),
            condvar: Condvar::new(),
        }
    }

    fn publish_progress(&self, progress: VoiceDownloadProgress) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.latest_progress = Some(progress);
        st.progress_seq = st.progress_seq.wrapping_add(1);
        self.condvar.notify_all();
    }

    fn finish(&self, outcome: Result<(), String>) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.result.is_none() {
            st.result = Some(outcome);
        }
        self.condvar.notify_all();
    }
}

fn registry() -> &'static Mutex<HashMap<GateKey, Arc<InFlightAsset>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<GateKey, Arc<InFlightAsset>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

struct WaiterGuard {
    entry: Arc<InFlightAsset>,
}

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        let prev = self.entry.waiters.fetch_sub(1, Ordering::AcqRel);
        if prev == 1 {
            let st = self.entry.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.result.is_none() {
                self.entry.shared_cancel.store(true, Ordering::Release);
            }
        }
    }
}

struct LeaderCleanup {
    key: GateKey,
    entry: Arc<InFlightAsset>,
    completed: bool,
}

impl Drop for LeaderCleanup {
    fn drop(&mut self) {
        let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
        if map
            .get(&self.key)
            .is_some_and(|cur| Arc::ptr_eq(cur, &self.entry))
        {
            map.remove(&self.key);
        }
        drop(map);
        if !self.completed {
            self.entry
                .finish(Err("Voice download worker ended unexpectedly.".into()));
        }
    }
}

fn canonical_root(root: &Path) -> PathBuf {
    std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf())
}

/// Runs `work` at most once concurrently for `(canonical_root, asset_key)`.
/// Concurrent callers attach to the active transfer, receive progress updates,
/// and only abort the underlying transfer when the last active waiter cancels.
pub(crate) fn run_single_flight<F>(
    root: &Path,
    asset_key: String,
    cancel: &Arc<AtomicBool>,
    on_progress: &mut impl FnMut(VoiceDownloadProgress),
    work: F,
) -> Result<(), String>
where
    F: FnOnce(Arc<AtomicBool>, &mut dyn FnMut(VoiceDownloadProgress)) -> Result<(), String>
        + Send
        + 'static,
{
    if cancel.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }

    let key = GateKey {
        root: canonical_root(root),
        asset: asset_key,
    };

    let (entry, is_leader) = {
        let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = map.get(&key) {
            let st = existing.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.result.is_none() && !existing.shared_cancel.load(Ordering::Acquire) {
                existing.waiters.fetch_add(1, Ordering::AcqRel);
                let cloned = Arc::clone(existing);
                drop(st);
                (cloned, false)
            } else {
                drop(st);
                let fresh = Arc::new(InFlightAsset::new());
                map.insert(key.clone(), Arc::clone(&fresh));
                (fresh, true)
            }
        } else {
            let fresh = Arc::new(InFlightAsset::new());
            map.insert(key.clone(), Arc::clone(&fresh));
            (fresh, true)
        }
    };

    let _waiter = WaiterGuard {
        entry: Arc::clone(&entry),
    };

    if is_leader {
        let worker_entry = Arc::clone(&entry);
        let worker_key = key.clone();
        let spawn = std::thread::Builder::new()
            .name("sage-voice-dl".into())
            .spawn(move || {
                let mut cleanup = LeaderCleanup {
                    key: worker_key,
                    entry: Arc::clone(&worker_entry),
                    completed: false,
                };
                let shared_cancel = Arc::clone(&worker_entry.shared_cancel);
                let mut emit = |progress: VoiceDownloadProgress| {
                    worker_entry.publish_progress(progress);
                };
                let outcome = work(shared_cancel, &mut emit);
                {
                    let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
                    if map
                        .get(&cleanup.key)
                        .is_some_and(|cur| Arc::ptr_eq(cur, &worker_entry))
                    {
                        map.remove(&cleanup.key);
                    }
                }
                worker_entry.finish(outcome);
                cleanup.completed = true;
            });
        if let Err(err) = spawn {
            let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
            if map.get(&key).is_some_and(|cur| Arc::ptr_eq(cur, &entry)) {
                map.remove(&key);
            }
            drop(map);
            let msg = format!("Failed to start voice download thread: {err}");
            entry.finish(Err(msg.clone()));
            return Err(msg);
        }
    }

    let mut seen_seq = 0u64;
    loop {
        let st = entry.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.progress_seq != seen_seq {
            seen_seq = st.progress_seq;
            let progress = st.latest_progress.clone();
            drop(st);
            if let Some(progress) = progress {
                on_progress(progress);
            }
            continue;
        }
        if let Some(outcome) = st.result.clone() {
            return outcome;
        }
        if cancel.load(Ordering::Acquire) {
            return Err(CANCELLED.into());
        }
        let (next_st, _) = entry
            .condvar
            .wait_timeout(st, CANCEL_POLL)
            .unwrap_or_else(|e| e.into_inner());
        drop(next_st);
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn active_download_count() -> usize {
    registry().lock().unwrap_or_else(|e| e.into_inner()).len()
}

#[cfg(any(test, feature = "test-support"))]
pub fn active_download_count_for_root(root: &Path) -> usize {
    let target = canonical_root(root);
    registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .keys()
        .filter(|key| key.root == target)
        .count()
}
