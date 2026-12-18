//! Cancellation and live progress for one workspace search, shared between the
//! caller's UI thread and the search's walk.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

/// Cheap clonable handle: the UI cancels a superseded search and reads how
/// many matches the running one has found so far.
#[derive(Debug, Clone, Default)]
pub struct SearchControl(Arc<(AtomicBool, AtomicUsize)>);

impl SearchControl {
    /// Stops the search at its next file boundary; it then returns no hits.
    pub fn cancel(&self) {
        self.0.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.0.load(Ordering::Relaxed)
    }

    /// Matches found so far, capped by the engine's result limit.
    pub fn matches_found(&self) -> usize {
        self.0.1.load(Ordering::Relaxed)
    }

    pub(super) fn note_matches(&self, count: usize) {
        self.0.1.store(count, Ordering::Relaxed);
    }
}
