use std::sync::atomic::{AtomicU64, Ordering};

/// Zero-allocation atomic counters attributing journal queueing, preemption,
/// group-commit coalescing, and SQLite commit duration (#1428).
#[derive(Debug, Default)]
pub(super) struct JournalMetrics {
    envelopes_enqueued: AtomicU64,
    envelopes_committed: AtomicU64,
    envelopes_failed: AtomicU64,
    group_commits: AtomicU64,
    coalesced_envelopes: AtomicU64,
    control_preemptions: AtomicU64,
    queue_wait_us_total: AtomicU64,
    queue_wait_us_max: AtomicU64,
    commit_us_total: AtomicU64,
    commit_us_max: AtomicU64,
}

impl JournalMetrics {
    pub(super) fn record_enqueued(&self) {
        self.envelopes_enqueued.fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn record_control_preemption(&self) {
        self.control_preemptions.fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn record_queue_wait_us(&self, us: u64) {
        self.queue_wait_us_total.fetch_add(us, Ordering::Relaxed);
        self.queue_wait_us_max.fetch_max(us, Ordering::Relaxed);
    }

    pub(super) fn record_group_commit(&self, batch_len: usize, commit_us: u64) {
        self.group_commits.fetch_add(1, Ordering::Relaxed);
        if batch_len > 1 {
            self.coalesced_envelopes
                .fetch_add((batch_len - 1) as u64, Ordering::Relaxed);
        }
        self.commit_us_total.fetch_add(commit_us, Ordering::Relaxed);
        self.commit_us_max.fetch_max(commit_us, Ordering::Relaxed);
    }

    pub(super) fn record_outcome(&self, ok: bool) {
        if ok {
            self.envelopes_committed.fetch_add(1, Ordering::Relaxed);
        } else {
            self.envelopes_failed.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub(super) fn envelopes_enqueued(&self) -> u64 {
        self.envelopes_enqueued.load(Ordering::Relaxed)
    }

    pub(super) fn envelopes_committed(&self) -> u64 {
        self.envelopes_committed.load(Ordering::Relaxed)
    }

    pub(super) fn envelopes_failed(&self) -> u64 {
        self.envelopes_failed.load(Ordering::Relaxed)
    }

    pub(super) fn group_commits(&self) -> u64 {
        self.group_commits.load(Ordering::Relaxed)
    }

    pub(super) fn coalesced_envelopes(&self) -> u64 {
        self.coalesced_envelopes.load(Ordering::Relaxed)
    }

    pub(super) fn control_preemptions(&self) -> u64 {
        self.control_preemptions.load(Ordering::Relaxed)
    }

    pub(super) fn queue_wait_us_total(&self) -> u64 {
        self.queue_wait_us_total.load(Ordering::Relaxed)
    }

    pub(super) fn queue_wait_us_max(&self) -> u64 {
        self.queue_wait_us_max.load(Ordering::Relaxed)
    }

    pub(super) fn commit_us_total(&self) -> u64 {
        self.commit_us_total.load(Ordering::Relaxed)
    }

    pub(super) fn commit_us_max(&self) -> u64 {
        self.commit_us_max.load(Ordering::Relaxed)
    }
}
