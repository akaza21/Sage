//! Byte- and count-bounded LRU map of parked tab undo histories (`#1405`).

use std::collections::HashMap;

use super::code_tab_state::TabUndoHistory;

/// Maximum total bytes retained across all parked tab undo histories (`#1405`).
pub const MAX_PARKED_UNDO_TOTAL_BYTES: usize = 4 * 1024 * 1024;
/// Maximum tab count retained in [`ParkedUndoMap`].
pub const MAX_PARKED_UNDO_TABS: usize = 64;

/// Byte- and count-bounded LRU map of parked undo histories for evicted clean tabs (`#1405`).
#[derive(Default)]
pub struct ParkedUndoMap {
    entries: HashMap<String, (u64, TabUndoHistory)>,
    total_bytes: usize,
    seq: u64,
}

impl ParkedUndoMap {
    pub fn park(&mut self, tab_id: String, history: TabUndoHistory) {
        self.park_with_limits(
            tab_id,
            history,
            MAX_PARKED_UNDO_TABS,
            MAX_PARKED_UNDO_TOTAL_BYTES,
        );
    }

    pub fn park_with_limits(
        &mut self,
        tab_id: String,
        history: TabUndoHistory,
        max_tabs: usize,
        max_bytes: usize,
    ) {
        if let Some((_, prev)) = self.entries.remove(&tab_id) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.total_bytes());
        }
        let added = history.total_bytes();
        if history.is_empty() || added > max_bytes || max_tabs == 0 {
            return;
        }
        self.seq = self.seq.wrapping_add(1);
        self.total_bytes = self.total_bytes.saturating_add(added);
        self.entries.insert(tab_id, (self.seq, history));
        self.evict_to(max_tabs, max_bytes);
    }

    pub fn take(&mut self, tab_id: &str) -> TabUndoHistory {
        let Some((_, history)) = self.entries.remove(tab_id) else {
            return TabUndoHistory::default();
        };
        self.total_bytes = self.total_bytes.saturating_sub(history.total_bytes());
        history
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        let total = &mut self.total_bytes;
        self.entries.retain(|id, (_, history)| {
            let keep_it = keep(id);
            if !keep_it {
                *total = total.saturating_sub(history.total_bytes());
            }
            keep_it
        });
    }

    pub fn trim_to_budget(&mut self, max_bytes: usize) {
        self.evict_to(MAX_PARKED_UNDO_TABS, max_bytes);
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn evict_to(&mut self, max_tabs: usize, max_bytes: usize) {
        while self.entries.len() > max_tabs || self.total_bytes > max_bytes {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (seq, _))| *seq)
                .map(|(id, _)| id.clone())
            else {
                self.total_bytes = 0;
                break;
            };
            if let Some((_, evicted)) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(evicted.total_bytes());
            }
        }
    }
}
