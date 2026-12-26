use std::{
    ops::{Deref, DerefMut},
    sync::MutexGuard,
};

use rusqlite::Connection;

use crate::{physical_storage::PhysicalStorage, read_pool::ReadPool};

pub struct WriteConnection<'a> {
    pub(crate) connection: MutexGuard<'a, Connection>,
    pub(crate) physical_storage: &'a PhysicalStorage,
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
        self.physical_storage.observe_after_write(&self.connection);
    }
}

pub struct ReadConnection<'a>(pub(crate) ReadConnectionInner<'a>);

impl<'a> ReadConnection<'a> {
    pub(crate) fn pooled(pool: &'a ReadPool, connection: Connection) -> Self {
        Self(ReadConnectionInner::Pooled {
            pool,
            connection: Some(connection),
        })
    }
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
        match &self.0 {
            ReadConnectionInner::Pooled { connection, .. } => {
                connection.as_ref().expect("pooled connection present")
            }
            ReadConnectionInner::Fallback(guard) => guard,
        }
    }
}

impl Drop for ReadConnection<'_> {
    fn drop(&mut self) {
        if let ReadConnectionInner::Pooled { pool, connection } = &mut self.0
            && let Some(connection) = connection.take()
        {
            pool.release(connection);
        }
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
