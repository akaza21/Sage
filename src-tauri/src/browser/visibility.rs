//! Updated and checked on the main thread so a queued release cannot undo a
//! tab switch or cover.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use super::BrowserState;

impl BrowserState {
    pub(crate) fn tab_is_sleeping(&self, label: &str) -> bool {
        self.page_visibility_for_tab(label)
            .is_none_or(|visibility| visibility.1.load(Ordering::Acquire))
    }
    pub(super) fn page_visibility_for_tab(&self, label: &str) -> Option<Arc<PageVisibility>> {
        Some(
            self.tabs
                .lock()
                .ok()?
                .entries
                .get(label)?
                .visibility
                .clone(),
        )
    }
}

pub(super) struct PageVisibility(AtomicBool, AtomicBool, AtomicU64);

impl Default for PageVisibility {
    fn default() -> Self {
        Self(
            AtomicBool::new(false),
            AtomicBool::new(true),
            AtomicU64::new(0),
        )
    }
}

impl PageVisibility {
    /// Advances the placement generation so any older in-flight hide/cover
    /// cannot hide the page after a newer placement.
    pub(super) fn next_generation(&self) -> u64 {
        self.2.fetch_add(1, Ordering::AcqRel).wrapping_add(1)
    }

    pub(super) fn is_current_generation(&self, generation: u64) -> bool {
        self.2.load(Ordering::Acquire) == generation
    }

    /// Answers whether the page was asleep, hidden rather than covered.
    pub(super) fn place(&self) -> bool {
        self.next_generation();
        let woke = self.1.swap(false, Ordering::AcqRel);
        self.0.store(true, Ordering::Release);
        woke
    }

    pub(super) fn hide(&self) {
        self.0.store(false, Ordering::Release);
    }

    pub(super) fn sleep(&self) {
        self.1.store(true, Ordering::Release);
    }

    /// The caller runs this check and the native show/focus on the main thread.
    pub(super) fn reveal(&self, show: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        if self.0.load(Ordering::Acquire) {
            show()
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
#[path = "visibility_tests.rs"]
mod tests;
