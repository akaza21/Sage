#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
use std::time::{Duration, Instant};
use std::{
    path::Path,
    sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use rusqlite::Connection;
use sage_core::error::AppResult;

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
pub(crate) struct ReadPool {
    idle: Mutex<Vec<Connection>>,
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
            anchor.verify_path(path)?;
            connections.push(reader);
        }
        Ok(Self {
            idle: Mutex::new(connections),
            available: Condvar::new(),
            closed: AtomicBool::new(false),
        })
    }

    pub(crate) fn acquire_within(&self, timeout: Duration) -> AppResult<Option<Connection>> {
        let deadline = Instant::now() + timeout;
        let mut idle = self
            .idle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if self.closed.load(Ordering::Acquire) {
                return Ok(None);
            }
            if let Some(connection) = idle.pop() {
                return Ok(Some(connection));
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return Err(sage_core::error::AppError::ResourceLimit(
                    "Database read pool is busy; timed out waiting for an available reader".into(),
                ));
            };
            let (guard, result) = self
                .available
                .wait_timeout(idle, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            idle = guard;
            if result.timed_out() && idle.is_empty() && !self.closed.load(Ordering::Acquire) {
                return Err(sage_core::error::AppError::ResourceLimit(
                    "Database read pool is busy; timed out waiting for an available reader".into(),
                ));
            }
        }
    }

    pub(crate) fn try_acquire(&self) -> Option<Connection> {
        let mut idle = self
            .idle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        idle.pop()
    }

    pub(crate) fn release(&self, connection: Connection) {
        if self.closed.load(Ordering::Acquire) {
            drop(connection);
            return;
        }
        let mut idle = self
            .idle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.closed.load(Ordering::Acquire) {
            drop(connection);
            return;
        }
        idle.push(connection);
        self.available.notify_one();
    }
}

impl ReadPool {
    pub(crate) fn shrink_memory(&self) {
        if let Ok(idle) = self.idle.try_lock() {
            for conn in idle.iter() {
                let _ = conn.execute_batch("PRAGMA shrink_memory;");
            }
        }
    }

    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let mut idle = self
            .idle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        idle.clear();
        self.available.notify_all();
    }
}
