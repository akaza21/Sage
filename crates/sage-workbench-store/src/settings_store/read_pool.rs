use std::{
    ops::Deref,
    path::Path,
    sync::{
        Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use rusqlite::{Connection, OpenFlags};
use sage_core::error::{AppError, AppResult};
use sage_core::sync::lock;
use sage_db::error::SqliteResultExt;

pub(super) const READ_POOL_SIZE: usize = 2;
pub(super) const READ_POOL_ACQUIRE_TIMEOUT: Duration = Duration::from_millis(50);

#[derive(Debug)]
pub(super) struct SettingsReadPool {
    idle: Mutex<Vec<Connection>>,
    available: Condvar,
    closed: AtomicBool,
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
            idle: Mutex::new(connections),
            available: Condvar::new(),
            closed: AtomicBool::new(false),
        })
    }

    pub(super) fn acquire_within(&self, timeout: Duration) -> AppResult<Option<Connection>> {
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
                return Err(AppError::ResourceLimit(
                    "Settings read pool is busy; timed out waiting for a reader".into(),
                ));
            };
            let (guard, result) = self
                .available
                .wait_timeout(idle, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            idle = guard;
            if result.timed_out() && idle.is_empty() && !self.closed.load(Ordering::Acquire) {
                return Err(AppError::ResourceLimit(
                    "Settings read pool is busy; timed out waiting for a reader".into(),
                ));
            }
        }
    }

    pub(super) fn available_count(&self) -> usize {
        if self.closed.load(Ordering::Acquire) {
            return 0;
        }
        lock(&self.idle).len()
    }

    pub(super) fn release(&self, connection: Connection) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let mut idle = lock(&self.idle);
        if !self.closed.load(Ordering::Acquire) {
            idle.push(connection);
            self.available.notify_one();
        }
    }

    pub(super) fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let mut idle = lock(&self.idle);
        idle.clear();
        self.available.notify_all();
    }
}

#[derive(Debug)]
pub(super) struct SettingsPoolState {
    pub(super) read_pool: Option<SettingsReadPool>,
    pub(super) is_file_backed: bool,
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
