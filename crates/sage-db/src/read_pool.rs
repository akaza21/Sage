use std::{
    path::Path,
    sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_core::sync::lock;

#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
use crate::error::SqliteResultExt;

/// Proves the database file at a path is still the one the migration opened
/// and anchored. The migration lives in the app, so it hands its anchor in.
pub trait PathAnchor: std::fmt::Debug + Send + Sync {
    fn verify_path(&self, path: &Path) -> AppResult<()>;
}

#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
pub(crate) const READ_POOL_SIZE: usize = 2;
#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
pub const READ_POOL_ACQUIRE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug)]
struct PoolState {
    idle: Vec<Connection>,
    checked_out: usize,
}

#[derive(Debug)]
pub(crate) struct ReadPool {
    state: Mutex<PoolState>,
    available: Condvar,
    closed: AtomicBool,
}

#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
impl ReadPool {
    pub(crate) fn open(
        path: &Path,
        anchor: &dyn PathAnchor,
        busy_timeout: Duration,
        size: usize,
    ) -> AppResult<Self> {
        let mut connections = Vec::with_capacity(size);
        for _ in 0..size {
            anchor.verify_path(path)?;
            let reader = Connection::open_with_flags(
                path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                    | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .db()?;
            reader.busy_timeout(busy_timeout).db()?;
            reader.pragma_update(None, "query_only", true).db()?;
            reader.pragma_update(None, "cache_size", -1024).db()?;
            reader.set_prepared_statement_cache_capacity(64);
            anchor.verify_path(path)?;
            connections.push(reader);
        }
        Ok(Self {
            state: Mutex::new(PoolState {
                idle: connections,
                checked_out: 0,
            }),
            available: Condvar::new(),
            closed: AtomicBool::new(false),
        })
    }

    pub(crate) fn acquire_within(&self, timeout: Duration) -> AppResult<Option<Connection>> {
        let deadline = Instant::now() + timeout;
        let mut state = lock(&self.state);
        loop {
            if self.closed.load(Ordering::Acquire) {
                return Ok(None);
            }
            if let Some(connection) = state.idle.pop() {
                state.checked_out = state.checked_out.saturating_add(1);
                return Ok(Some(connection));
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return Err(sage_core::error::AppError::ResourceLimit(
                    "Database read pool is busy; timed out waiting for an available reader".into(),
                ));
            };
            let (guard, result) = self
                .available
                .wait_timeout(state, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state = guard;
            if result.timed_out() && state.idle.is_empty() && !self.closed.load(Ordering::Acquire) {
                return Err(sage_core::error::AppError::ResourceLimit(
                    "Database read pool is busy; timed out waiting for an available reader".into(),
                ));
            }
        }
    }

    pub(crate) fn checked_out(&self) -> usize {
        lock(&self.state).checked_out
    }
}

impl ReadPool {
    pub(crate) fn try_acquire(&self) -> Option<Connection> {
        let mut state = lock(&self.state);
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        let connection = state.idle.pop()?;
        state.checked_out = state.checked_out.saturating_add(1);
        Some(connection)
    }

    pub(crate) fn release(&self, connection: Connection) {
        let mut state = lock(&self.state);
        state.checked_out = state.checked_out.saturating_sub(1);
        if self.closed.load(Ordering::Acquire) {
            drop(connection);
            if state.checked_out == 0 {
                self.available.notify_all();
            }
            return;
        }
        state.idle.push(connection);
        self.available.notify_one();
    }

    /// Closes the pool, drops idle readers immediately, and waits boundedly up to
    /// `timeout` for checked-out readers to return so a shutdown WAL truncate is
    /// not blocked by in-flight read queries.
    pub(crate) fn close_within(&self, timeout: Duration) -> bool {
        self.closed.store(true, Ordering::Release);
        let deadline = Instant::now() + timeout;
        let mut state = lock(&self.state);
        state.idle.clear();
        self.available.notify_all();
        while state.checked_out > 0 {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            let (guard, result) = self
                .available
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
