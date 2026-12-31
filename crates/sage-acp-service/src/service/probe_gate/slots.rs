use std::collections::HashSet;
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, Ordering},
};

use sage_core::sync::lock;

pub(super) type EpochPair = (u64, u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProbeKind {
    Models,
    Commands,
    Quota,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HarnessProbeKey {
    pub harness_id: String,
    pub kind: ProbeKind,
    pub scope: String,
}

impl HarnessProbeKey {
    pub fn new(harness_id: impl Into<String>, kind: ProbeKind, scope: impl Into<String>) -> Self {
        Self {
            harness_id: harness_id.into(),
            kind,
            scope: scope.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbePriority {
    /// Background / speculative work subject to the bounded speculative concurrency cap.
    Speculative,
    /// Explicit user or active-harness demand; bypasses the speculative cap so slow background
    /// probes never starve a ready chosen harness.
    Interactive,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProbeCoordinatorStats {
    pub active_flights: usize,
    pub active_speculative: usize,
    pub cached_entries: usize,
    pub shared_joins: u64,
    pub executed_probes: u64,
    pub cache_hits: u64,
}

pub(super) struct InFlight<T> {
    pub(super) epoch: EpochPair,
    outcome: Mutex<Option<Option<T>>>,
    done: Condvar,
}

impl<T: Clone> InFlight<T> {
    pub(super) fn new(epoch: EpochPair) -> Arc<Self> {
        Arc::new(Self {
            epoch,
            outcome: Mutex::new(None),
            done: Condvar::new(),
        })
    }

    pub(super) fn finish(&self, value: Option<T>) {
        let mut outcome = lock(&self.outcome);
        if outcome.is_none() {
            *outcome = Some(value);
            self.done.notify_all();
        }
    }

    pub(super) fn wait(&self, stopped: &AtomicBool) -> Option<T> {
        let mut outcome = lock(&self.outcome);
        loop {
            if let Some(result) = outcome.as_ref() {
                return result.clone();
            }
            if stopped.load(Ordering::Acquire) {
                return None;
            }
            outcome = self
                .done
                .wait(outcome)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }
}

pub(super) struct SpeculativeSlots {
    active: Mutex<usize>,
    available: Condvar,
    pub(super) limit: usize,
}

impl SpeculativeSlots {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            active: Mutex::new(0),
            available: Condvar::new(),
            limit: limit.max(1),
        }
    }

    pub(super) fn acquire<'a>(&'a self, stopped: &AtomicBool) -> Option<SpeculativeSlotGuard<'a>> {
        let mut active = lock(&self.active);
        while *active >= self.limit {
            if stopped.load(Ordering::Acquire) {
                return None;
            }
            active = self
                .available
                .wait(active)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        if stopped.load(Ordering::Acquire) {
            return None;
        }
        *active += 1;
        Some(SpeculativeSlotGuard { slots: self })
    }

    pub(super) fn active_count(&self) -> usize {
        *lock(&self.active)
    }

    pub(super) fn notify_all(&self) {
        self.available.notify_all();
    }
}

pub(super) struct SpeculativeSlotGuard<'a> {
    slots: &'a SpeculativeSlots,
}

impl Drop for SpeculativeSlotGuard<'_> {
    fn drop(&mut self) {
        let mut active = lock(&self.slots.active);
        *active = active.saturating_sub(1);
        self.slots.available.notify_one();
    }
}

/// Orders speculative prewarm targets: preferred harness first, deduplicated, and excluding
/// `usage_probe_on_demand_only` harnesses from curated metadata.
pub fn order_prewarm_targets(
    harness_ids: &[String],
    preferred_harness_id: Option<&str>,
) -> Vec<String> {
    let mut seen = HashSet::with_capacity(harness_ids.len());
    let mut ordered = Vec::with_capacity(harness_ids.len());
    let eligible = |id: &str| {
        !sage_acp_core::known_harness_spec(id).is_some_and(|spec| spec.usage_probe_on_demand_only)
    };
    if let Some(preferred) = preferred_harness_id
        && harness_ids.iter().any(|id| id == preferred)
        && eligible(preferred)
        && seen.insert(preferred.to_owned())
    {
        ordered.push(preferred.to_owned());
    }
    for id in harness_ids {
        if eligible(id) && seen.insert(id.clone()) {
            ordered.push(id.clone());
        }
    }
    ordered
}
