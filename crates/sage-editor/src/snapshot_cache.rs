//! Bounded off-UI-thread revision snapshot cache (`#1403`).
//!
//! UI threads capture an immutable revision handle (`CapturedRevision`) in O(1)
//! without flattening large ropes/documents. Background workers (save, Save As,
//! autosave, recovery, full-sync LSP) call [`CapturedRevision::materialize_with`]
//! so identical revisions are flattened at most once and share one `Arc<str>`.

use std::{
    fmt,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use sage_core::sync::lock;

struct CachedRevision {
    revision: u64,
    text: Arc<str>,
}

type WaiterState = (Mutex<Option<Option<Arc<str>>>>, Condvar);

struct InFlight {
    revision: u64,
    epoch: u64,
    waiter: Arc<WaiterState>,
}

#[derive(Default)]
struct SlotState {
    epoch: u64,
    cached: Option<CachedRevision>,
    in_flight: Option<InFlight>,
}

/// Bounded single-slot snapshot cache holding at most one latest materialized
/// `(revision, Arc<str>)` for a document.
#[derive(Clone, Default)]
pub struct RevisionSnapshotSlot {
    inner: Arc<Mutex<SlotState>>,
    materializations: Arc<AtomicU64>,
}

impl fmt::Debug for RevisionSnapshotSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.inner);
        f.debug_struct("RevisionSnapshotSlot")
            .field(
                "cached_revision",
                &state.cached.as_ref().map(|c| c.revision),
            )
            .field(
                "cached_bytes",
                &state.cached.as_ref().map_or(0, |c| c.text.len()),
            )
            .field("materializations", &self.materialization_count())
            .finish()
    }
}

impl RevisionSnapshotSlot {
    pub fn new() -> Self {
        Self::default()
    }

    /// Captures an immutable revision handle in O(1) without flattening `source`.
    pub fn capture<S>(&self, revision: u64, source: S) -> CapturedRevision<S> {
        CapturedRevision {
            revision,
            source,
            slot: self.clone(),
        }
    }

    /// Returns the cached text for `revision` in O(1) if already materialized.
    pub fn get(&self, revision: u64) -> Option<Arc<str>> {
        let state = lock(&self.inner);
        state
            .cached
            .as_ref()
            .filter(|entry| entry.revision == revision)
            .map(|entry| Arc::clone(&entry.text))
    }

    /// Drops any retained snapshot immediately (e.g. on reload, eviction, or sleep).
    pub fn clear(&self) {
        let mut state = lock(&self.inner);
        state.epoch = state.epoch.wrapping_add(1);
        state.cached = None;
        state.in_flight = None;
    }

    /// Number of bytes currently retained in the cache slot (0 when empty).
    pub fn cached_bytes(&self) -> usize {
        lock(&self.inner)
            .cached
            .as_ref()
            .map_or(0, |entry| entry.text.len())
    }

    /// Number of times a background flatten actually ran through this slot.
    pub fn materialization_count(&self) -> u64 {
        self.materializations.load(Ordering::Relaxed)
    }
}

/// Immutable captured document revision whose text is materialized lazily off
/// the UI thread and shared across concurrent consumers of the same revision.
#[derive(Clone, Debug)]
pub struct CapturedRevision<S> {
    revision: u64,
    source: S,
    slot: RevisionSnapshotSlot,
}

impl<S> CapturedRevision<S> {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn source(&self) -> &S {
        &self.source
    }

    pub fn into_source(self) -> S {
        self.source
    }

    /// Materializes the text off the UI thread, sharing a single `Arc<str>`
    /// across sequential and concurrent callers for the same revision.
    pub fn materialize_with(&self, flatten: impl FnOnce(&S) -> String) -> Arc<str> {
        let mut flatten = Some(flatten);
        loop {
            let (epoch, own_waiter, peer_waiter) = {
                let mut state = lock(&self.slot.inner);
                if let Some(cached) = &state.cached
                    && cached.revision == self.revision
                {
                    return Arc::clone(&cached.text);
                }
                if let Some(flight) = &state.in_flight
                    && flight.revision == self.revision
                    && flight.epoch == state.epoch
                {
                    (state.epoch, None, Some(Arc::clone(&flight.waiter)))
                } else {
                    let epoch = state.epoch;
                    let can_register = state.in_flight.as_ref().is_none_or(|flight| {
                        flight.epoch != epoch || flight.revision < self.revision
                    });
                    let waiter = can_register.then(|| {
                        let waiter: Arc<WaiterState> = Arc::new((Mutex::new(None), Condvar::new()));
                        state.in_flight = Some(InFlight {
                            revision: self.revision,
                            epoch,
                            waiter: Arc::clone(&waiter),
                        });
                        waiter
                    });
                    (epoch, waiter, None)
                }
            };

            if let Some(waiter) = peer_waiter {
                let mut done = lock(&waiter.0);
                while done.is_none() {
                    done = waiter
                        .1
                        .wait(done)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
                if let Some(Some(text)) = done.as_ref() {
                    return Arc::clone(text);
                }
                continue;
            }

            let mut guard = InFlightGuard {
                slot: &self.slot.inner,
                waiter: own_waiter,
                completed: false,
            };
            let producer = flatten.take().expect("flatten runs at most once");
            let produced: Arc<str> = Arc::from(producer(&self.source));
            self.slot.materializations.fetch_add(1, Ordering::Relaxed);

            let shared = {
                let mut state = lock(&self.slot.inner);
                let shared = if state.epoch == epoch {
                    match &state.cached {
                        Some(existing) if existing.revision == self.revision => {
                            Arc::clone(&existing.text)
                        }
                        Some(existing) if existing.revision > self.revision => produced,
                        _ => {
                            state.cached = Some(CachedRevision {
                                revision: self.revision,
                                text: Arc::clone(&produced),
                            });
                            produced
                        }
                    }
                } else {
                    produced
                };
                guard.clear_slot_locked(&mut state);
                shared
            };
            guard.complete(Some(Arc::clone(&shared)));
            return shared;
        }
    }
}

impl<S: fmt::Display> CapturedRevision<S> {
    pub fn materialize_display(&self) -> Arc<str> {
        self.materialize_with(ToString::to_string)
    }
}

struct InFlightGuard<'a> {
    slot: &'a Mutex<SlotState>,
    waiter: Option<Arc<WaiterState>>,
    completed: bool,
}

impl InFlightGuard<'_> {
    fn clear_slot_locked(&self, state: &mut SlotState) {
        if let Some(waiter) = &self.waiter
            && state
                .in_flight
                .as_ref()
                .is_some_and(|flight| Arc::ptr_eq(&flight.waiter, waiter))
        {
            state.in_flight = None;
        }
    }

    fn complete(&mut self, outcome: Option<Arc<str>>) {
        self.completed = true;
        if let Some(waiter) = self.waiter.take() {
            *lock(&waiter.0) = Some(outcome);
            waiter.1.notify_all();
        }
    }
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        if !self.completed && self.waiter.is_some() {
            let mut state = lock(self.slot);
            self.clear_slot_locked(&mut state);
            drop(state);
            self.complete(None);
        }
    }
}
