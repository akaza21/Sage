use std::sync::{
    Condvar, Mutex,
    atomic::{AtomicBool, Ordering},
};
#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
use std::{
    path::Path,
    time::{Duration, Instant},
};

use rusqlite::Connection;
use sage_core::sync::lock;

#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
use crate::connections::{PathAnchor, open_reader};
#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
use sage_core::error::AppResult;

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
        let connections = (0..size)
            .map(|_| open_reader(path, anchor, busy_timeout))
            .collect::<AppResult<Vec<_>>>()?;
        Ok(Self {
            idle: Mutex::new(connections),
            available: Condvar::new(),
            closed: AtomicBool::new(false),
        })
    }

    pub(crate) fn acquire_within(&self, timeout: Duration) -> AppResult<Option<Connection>> {
        let deadline = Instant::now() + timeout;
        let mut idle = lock(&self.idle);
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
        let mut idle = lock(&self.idle);
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        idle.pop()
    }

    pub(crate) fn release(&self, connection: Connection) {
        let mut idle = lock(&self.idle);
        if !self.closed.load(Ordering::Acquire) {
            idle.push(connection);
            self.available.notify_one();
        }
    }
}

impl ReadPool {
    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::Release);
        lock(&self.idle).clear();
        self.available.notify_all();
    }
}
