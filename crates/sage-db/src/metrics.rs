//! Zero-allocation atomic contention, wait, and WAL checkpoint telemetry for `Database`.

use std::{
    sync::atomic::{AtomicI64, AtomicU64, Ordering},
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointMode {
    Passive,
    Truncate,
}

impl CheckpointMode {
    pub(crate) const fn pragma_sql(self) -> &'static str {
        match self {
            Self::Passive => "PRAGMA wal_checkpoint(PASSIVE)",
            Self::Truncate => "PRAGMA wal_checkpoint(TRUNCATE)",
        }
    }
}

/// Point-in-time copy of all `DbMetrics` counters and phase timings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DbMetricsSnapshot {
    pub read_acquires: u64,
    pub read_acquire_wait_us: u64,
    pub read_acquire_wait_max_us: u64,
    pub read_hold_us: u64,
    pub read_hold_max_us: u64,
    pub read_pool_fallbacks: u64,
    pub read_pool_timeouts: u64,
    pub write_acquires: u64,
    pub write_mutex_wait_us: u64,
    pub write_mutex_wait_max_us: u64,
    pub write_hold_us: u64,
    pub write_hold_max_us: u64,
    pub admit_metadata_us: u64,
    pub metadata_stat_calls: u64,
    pub sql_exec_us: u64,
    pub commit_us: u64,
    pub commits: u64,
    pub passive_checkpoints: u64,
    pub truncate_checkpoints: u64,
    pub checkpoint_us: u64,
    pub checkpoint_max_us: u64,
    pub checkpoint_busy_count: u64,
    pub last_wal_log_frames: i64,
    pub last_wal_checkpointed_frames: i64,
    pub last_wal_file_bytes: u64,
    pub wal_hard_stops: u64,
}

impl DbMetricsSnapshot {
    /// Number of WAL frames that were not checkpointed in the latest checkpoint observation.
    pub fn uncheckpointed_wal_frames(self) -> i64 {
        self.last_wal_log_frames
            .saturating_sub(self.last_wal_checkpointed_frames)
            .max(0)
    }
}

/// Atomic latency and contention counters attached to a `Database`.
#[derive(Debug, Default)]
pub struct DbMetrics {
    read_acquires: AtomicU64,
    read_acquire_wait_us: AtomicU64,
    read_acquire_wait_max_us: AtomicU64,
    read_hold_us: AtomicU64,
    read_hold_max_us: AtomicU64,
    read_pool_fallbacks: AtomicU64,
    read_pool_timeouts: AtomicU64,
    write_acquires: AtomicU64,
    write_mutex_wait_us: AtomicU64,
    write_mutex_wait_max_us: AtomicU64,
    write_hold_us: AtomicU64,
    write_hold_max_us: AtomicU64,
    admit_metadata_us: AtomicU64,
    metadata_stat_calls: AtomicU64,
    sql_exec_us: AtomicU64,
    commit_us: AtomicU64,
    commits: AtomicU64,
    passive_checkpoints: AtomicU64,
    truncate_checkpoints: AtomicU64,
    checkpoint_us: AtomicU64,
    checkpoint_max_us: AtomicU64,
    checkpoint_busy_count: AtomicU64,
    last_wal_log_frames: AtomicI64,
    last_wal_checkpointed_frames: AtomicI64,
    last_wal_file_bytes: AtomicU64,
    wal_hard_stops: AtomicU64,
}

impl DbMetrics {
    pub fn snapshot(&self) -> DbMetricsSnapshot {
        DbMetricsSnapshot {
            read_acquires: self.read_acquires.load(Ordering::Relaxed),
            read_acquire_wait_us: self.read_acquire_wait_us.load(Ordering::Relaxed),
            read_acquire_wait_max_us: self.read_acquire_wait_max_us.load(Ordering::Relaxed),
            read_hold_us: self.read_hold_us.load(Ordering::Relaxed),
            read_hold_max_us: self.read_hold_max_us.load(Ordering::Relaxed),
            read_pool_fallbacks: self.read_pool_fallbacks.load(Ordering::Relaxed),
            read_pool_timeouts: self.read_pool_timeouts.load(Ordering::Relaxed),
            write_acquires: self.write_acquires.load(Ordering::Relaxed),
            write_mutex_wait_us: self.write_mutex_wait_us.load(Ordering::Relaxed),
            write_mutex_wait_max_us: self.write_mutex_wait_max_us.load(Ordering::Relaxed),
            write_hold_us: self.write_hold_us.load(Ordering::Relaxed),
            write_hold_max_us: self.write_hold_max_us.load(Ordering::Relaxed),
            admit_metadata_us: self.admit_metadata_us.load(Ordering::Relaxed),
            metadata_stat_calls: self.metadata_stat_calls.load(Ordering::Relaxed),
            sql_exec_us: self.sql_exec_us.load(Ordering::Relaxed),
            commit_us: self.commit_us.load(Ordering::Relaxed),
            commits: self.commits.load(Ordering::Relaxed),
            passive_checkpoints: self.passive_checkpoints.load(Ordering::Relaxed),
            truncate_checkpoints: self.truncate_checkpoints.load(Ordering::Relaxed),
            checkpoint_us: self.checkpoint_us.load(Ordering::Relaxed),
            checkpoint_max_us: self.checkpoint_max_us.load(Ordering::Relaxed),
            checkpoint_busy_count: self.checkpoint_busy_count.load(Ordering::Relaxed),
            last_wal_log_frames: self.last_wal_log_frames.load(Ordering::Relaxed),
            last_wal_checkpointed_frames: self.last_wal_checkpointed_frames.load(Ordering::Relaxed),
            last_wal_file_bytes: self.last_wal_file_bytes.load(Ordering::Relaxed),
            wal_hard_stops: self.wal_hard_stops.load(Ordering::Relaxed),
        }
    }

    pub fn reset(&self) {
        self.read_acquires.store(0, Ordering::Relaxed);
        self.read_acquire_wait_us.store(0, Ordering::Relaxed);
        self.read_acquire_wait_max_us.store(0, Ordering::Relaxed);
        self.read_hold_us.store(0, Ordering::Relaxed);
        self.read_hold_max_us.store(0, Ordering::Relaxed);
        self.read_pool_fallbacks.store(0, Ordering::Relaxed);
        self.read_pool_timeouts.store(0, Ordering::Relaxed);
        self.write_acquires.store(0, Ordering::Relaxed);
        self.write_mutex_wait_us.store(0, Ordering::Relaxed);
        self.write_mutex_wait_max_us.store(0, Ordering::Relaxed);
        self.write_hold_us.store(0, Ordering::Relaxed);
        self.write_hold_max_us.store(0, Ordering::Relaxed);
        self.admit_metadata_us.store(0, Ordering::Relaxed);
        self.metadata_stat_calls.store(0, Ordering::Relaxed);
        self.sql_exec_us.store(0, Ordering::Relaxed);
        self.commit_us.store(0, Ordering::Relaxed);
        self.commits.store(0, Ordering::Relaxed);
        self.passive_checkpoints.store(0, Ordering::Relaxed);
        self.truncate_checkpoints.store(0, Ordering::Relaxed);
        self.checkpoint_us.store(0, Ordering::Relaxed);
        self.checkpoint_max_us.store(0, Ordering::Relaxed);
        self.checkpoint_busy_count.store(0, Ordering::Relaxed);
        self.last_wal_log_frames.store(0, Ordering::Relaxed);
        self.last_wal_checkpointed_frames
            .store(0, Ordering::Relaxed);
        self.last_wal_file_bytes.store(0, Ordering::Relaxed);
        self.wal_hard_stops.store(0, Ordering::Relaxed);
    }

    pub fn record_sql_exec(&self, elapsed: Duration) {
        self.sql_exec_us
            .fetch_add(duration_us(elapsed), Ordering::Relaxed);
    }

    pub fn record_commit(&self, elapsed: Duration) {
        self.commits.fetch_add(1, Ordering::Relaxed);
        self.commit_us
            .fetch_add(duration_us(elapsed), Ordering::Relaxed);
    }

    pub(crate) fn record_checkpoint(
        &self,
        mode: CheckpointMode,
        elapsed: Duration,
        busy: bool,
        log_frames: i64,
        checkpointed_frames: i64,
        wal_file_bytes: u64,
    ) {
        let us = duration_us(elapsed);
        match mode {
            CheckpointMode::Passive => {
                self.passive_checkpoints.fetch_add(1, Ordering::Relaxed);
            }
            CheckpointMode::Truncate => {
                self.truncate_checkpoints.fetch_add(1, Ordering::Relaxed);
            }
        }
        self.checkpoint_us.fetch_add(us, Ordering::Relaxed);
        self.checkpoint_max_us.fetch_max(us, Ordering::Relaxed);
        if busy {
            self.checkpoint_busy_count.fetch_add(1, Ordering::Relaxed);
        }
        self.last_wal_log_frames
            .store(log_frames, Ordering::Relaxed);
        self.last_wal_checkpointed_frames
            .store(checkpointed_frames, Ordering::Relaxed);
        self.last_wal_file_bytes
            .store(wal_file_bytes, Ordering::Relaxed);
    }
}

#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
impl DbMetrics {
    pub(crate) fn record_read_acquire(&self, wait: Duration, fallback: bool) {
        let us = duration_us(wait);
        self.read_acquires.fetch_add(1, Ordering::Relaxed);
        self.read_acquire_wait_us.fetch_add(us, Ordering::Relaxed);
        self.read_acquire_wait_max_us
            .fetch_max(us, Ordering::Relaxed);
        if fallback {
            self.read_pool_fallbacks.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub(crate) fn record_read_timeout(&self, wait: Duration) {
        let us = duration_us(wait);
        self.read_pool_timeouts.fetch_add(1, Ordering::Relaxed);
        self.read_acquire_wait_us.fetch_add(us, Ordering::Relaxed);
        self.read_acquire_wait_max_us
            .fetch_max(us, Ordering::Relaxed);
    }

    pub(crate) fn record_read_hold(&self, elapsed: Duration) {
        let us = duration_us(elapsed);
        self.read_hold_us.fetch_add(us, Ordering::Relaxed);
        self.read_hold_max_us.fetch_max(us, Ordering::Relaxed);
    }

    pub(crate) fn record_write_acquire(&self, wait: Duration) {
        let us = duration_us(wait);
        self.write_acquires.fetch_add(1, Ordering::Relaxed);
        self.write_mutex_wait_us.fetch_add(us, Ordering::Relaxed);
        self.write_mutex_wait_max_us
            .fetch_max(us, Ordering::Relaxed);
    }

    pub(crate) fn record_write_hold(&self, elapsed: Duration) {
        let us = duration_us(elapsed);
        self.write_hold_us.fetch_add(us, Ordering::Relaxed);
        self.write_hold_max_us.fetch_max(us, Ordering::Relaxed);
    }

    pub(crate) fn record_admit_metadata(&self, elapsed: Duration) {
        self.admit_metadata_us
            .fetch_add(duration_us(elapsed), Ordering::Relaxed);
    }

    pub(crate) fn record_metadata_stat(&self, count: u64) {
        self.metadata_stat_calls.fetch_add(count, Ordering::Relaxed);
    }

    pub(crate) fn record_wal_file_bytes(&self, bytes: u64) {
        self.last_wal_file_bytes.store(bytes, Ordering::Relaxed);
    }

    pub(crate) fn record_wal_hard_stop(&self) {
        self.wal_hard_stops.fetch_add(1, Ordering::Relaxed);
    }
}

fn duration_us(elapsed: Duration) -> u64 {
    u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX)
}
