use std::{
    ops::Deref,
    path::Path,
    sync::{
        Condvar, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use rusqlite::{Connection, OpenFlags};
use sage_core::error::{AppError, AppResult};
use sage_core::sync::lock;
use sage_db::error::SqliteResultExt;

pub(super) const READ_POOL_SIZE: usize = 2;
pub(super) const READ_POOL_ACQUIRE_TIMEOUT: Duration = Duration::from_millis(50);
pub const DEFAULT_SETTINGS_READER_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);

/// Summary returned by coalesced `SettingsStore` shutdown checkpointing (#1443).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SettingsShutdownReport {
    pub readers_drained: bool,
    pub wal_busy: bool,
    pub wal_log_frames: i64,
    pub wal_checkpointed_frames: i64,
    pub journal_mode_deleted: bool,
}

#[derive(Debug)]
struct PoolInner {
    idle: Vec<Connection>,
    checked_out: usize,
    closed: bool,
}

#[derive(Debug)]
pub(super) struct SettingsReadPool {
    inner: Mutex<PoolInner>,
    changed: Condvar,
}

impl SettingsReadPool {
    pub(super) fn open(path: &Path, size: usize) -> AppResult<Self> {
        let mut connections = Vec::with_capacity(size);
        for _ in 0..size {
            let reader = Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .db()?;
            reader.busy_timeout(Duration::from_millis(500)).db()?;
            reader.pragma_update(None, "query_only", true).db()?;
            reader.pragma_update(None, "cache_size", -512).db()?;
            connections.push(reader);
        }
        Ok(Self {
            inner: Mutex::new(PoolInner {
                idle: connections,
                checked_out: 0,
                closed: false,
            }),
            changed: Condvar::new(),
        })
    }

    pub(super) fn acquire_within(&self, timeout: Duration) -> AppResult<Option<Connection>> {
        let deadline = Instant::now() + timeout;
        let mut state = lock(&self.inner);
        loop {
            if state.closed {
                return Ok(None);
            }
            if let Some(connection) = state.idle.pop() {
                state.checked_out = state.checked_out.saturating_add(1);
                return Ok(Some(connection));
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return Err(AppError::ResourceLimit(
                    "Settings read pool is busy; timed out waiting for a reader".into(),
                ));
            };
            let (guard, result) = self
                .changed
                .wait_timeout(state, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state = guard;
            if result.timed_out() && state.idle.is_empty() && !state.closed {
                return Err(AppError::ResourceLimit(
                    "Settings read pool is busy; timed out waiting for a reader".into(),
                ));
            }
        }
    }

    pub(super) fn available_count(&self) -> usize {
        let state = lock(&self.inner);
        if state.closed { 0 } else { state.idle.len() }
    }

    pub(super) fn checked_out(&self) -> usize {
        lock(&self.inner).checked_out
    }

    pub(super) fn release(&self, connection: Connection) {
        let mut state = lock(&self.inner);
        state.checked_out = state.checked_out.saturating_sub(1);
        if !state.closed {
            state.idle.push(connection);
        }
        // Drop outside if closed happens when `connection` falls out of scope below.
        self.changed.notify_all();
    }

    /// Marks the pool closed, drops idle readers, and waits up to `timeout`
    /// for all checked-out readers to be returned before WAL truncation (#1443).
    pub(super) fn close_within(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = lock(&self.inner);
        state.closed = true;
        state.idle.clear();
        self.changed.notify_all();
        while state.checked_out > 0 {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            let (guard, result) = self
                .changed
                .wait_timeout(state, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state = guard;
            if result.timed_out() && state.checked_out > 0 {
                return false;
            }
        }
        true
    }
}

#[derive(Debug)]
pub(super) struct SettingsPoolState {
    pub(super) read_pool: Option<SettingsReadPool>,
    pub(super) is_file_backed: bool,
    pub(super) write_generation: AtomicU64,
    pub(super) write_count: AtomicU64,
    pub(super) chat_read_marks_generation: AtomicU64,
    pub(super) last_shutdown: Mutex<Option<(u64, SettingsShutdownReport)>>,
    pub(super) migrated_on_open: bool,
}

impl SettingsPoolState {
    pub(super) fn new(
        read_pool: Option<SettingsReadPool>,
        is_file_backed: bool,
        migrated_on_open: bool,
    ) -> Self {
        Self {
            read_pool,
            is_file_backed,
            write_generation: AtomicU64::new(0),
            write_count: AtomicU64::new(0),
            chat_read_marks_generation: AtomicU64::new(0),
            last_shutdown: Mutex::new(None),
            migrated_on_open,
        }
    }

    pub(super) fn record_write(&self) {
        self.write_generation.fetch_add(1, Ordering::AcqRel);
        self.write_count.fetch_add(1, Ordering::AcqRel);
    }
}

pub(super) enum SettingsReadConnection<'a> {
    Pooled {
        pool: &'a SettingsReadPool,
        connection: Option<Connection>,
    },
    Fallback(MutexGuard<'a, Connection>),
}

impl Deref for SettingsReadConnection<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        match self {
            Self::Pooled { connection, .. } => {
                connection.as_ref().expect("pooled connection present")
            }
            Self::Fallback(guard) => guard,
        }
    }
}

impl Drop for SettingsReadConnection<'_> {
    fn drop(&mut self) {
        if let Self::Pooled { pool, connection } = self
            && let Some(connection) = connection.take()
        {
            pool.release(connection);
        }
    }
}
