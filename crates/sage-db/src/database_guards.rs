use std::{
    ops::{Deref, DerefMut},
    sync::{
        MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use rusqlite::Connection;

use crate::{metrics::DbMetrics, physical_storage::PhysicalStorage, read_pool::ReadPool};

pub struct WriteConnection<'a> {
    pub(crate) connection: MutexGuard<'a, Connection>,
    pub(crate) physical_storage: &'a PhysicalStorage,
    pub(crate) metrics: &'a DbMetrics,
    pub(crate) write_generation: &'a AtomicU64,
    pub(crate) acquired_at: Instant,
    pub(crate) start_total_changes: u64,
    pub(crate) generation_bumped: bool,
}

impl WriteConnection<'_> {
    pub(crate) fn mark_generation_bumped(&mut self) {
        self.generation_bumped = true;
    }
}

impl Deref for WriteConnection<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        &self.connection
    }
}

impl DerefMut for WriteConnection<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        &mut self.connection
    }
}

impl Drop for WriteConnection<'_> {
    fn drop(&mut self) {
        if !self.generation_bumped && self.connection.total_changes() != self.start_total_changes {
            self.write_generation.fetch_add(1, Ordering::AcqRel);
        }
        self.physical_storage
            .observe_after_write(&self.connection, self.metrics);
        self.metrics.record_write_hold(self.acquired_at.elapsed());
    }
}

pub struct ReadConnection<'a> {
    pub(crate) inner: ReadConnectionInner<'a>,
    pub(crate) metrics: &'a DbMetrics,
    pub(crate) acquired_at: Instant,
}

pub(crate) enum ReadConnectionInner<'a> {
    Pooled {
        pool: &'a ReadPool,
        connection: Option<Connection>,
    },
    Fallback(MutexGuard<'a, Connection>),
}

impl Deref for ReadConnection<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        match &self.inner {
            ReadConnectionInner::Pooled { connection, .. } => {
                connection.as_ref().expect("pooled connection present")
            }
            ReadConnectionInner::Fallback(guard) => guard,
        }
    }
}

impl Drop for ReadConnection<'_> {
    fn drop(&mut self) {
        if let ReadConnectionInner::Pooled { pool, connection } = &mut self.inner
            && let Some(connection) = connection.take()
        {
            pool.release(connection);
        }
        self.metrics.record_read_hold(self.acquired_at.elapsed());
    }
}

pub struct SearchReaderGuard<'a> {
    pub(crate) connection: MutexGuard<'a, Option<Connection>>,
}

impl Deref for SearchReaderGuard<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.connection.as_ref().expect("search reader present")
    }
}

impl DerefMut for SearchReaderGuard<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        self.connection.as_mut().expect("search reader present")
    }
}
