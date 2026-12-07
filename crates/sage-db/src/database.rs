use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use rusqlite::Connection;
use sage_core::error::AppResult;

const READ_POOL_SIZE: usize = 4;

#[cfg(any(feature = "test-support", all(windows, feature = "fixture")))]
use crate::physical_storage::WalConvergenceReceipt;
use crate::{
    error::SqliteResultExt,
    physical_storage::{PhysicalStorage, StorageLimits},
};

/// Proves the database file at a path is still the one the migration opened
/// and anchored. The migration lives in the app, so it hands its anchor in.
pub trait PathAnchor: std::fmt::Debug + Send + Sync {
    fn verify_path(&self, path: &Path) -> AppResult<()>;
}

/// How `Database::open` sets up the connections it hands out.
#[derive(Debug, Clone, Copy)]
pub struct DatabaseOptions {
    /// How long the chat search reader waits for a writer's lock.
    pub reader_busy_timeout: Duration,
    pub storage_limits: StorageLimits,
}

#[derive(Debug)]
struct ReadPool {
    idle: Mutex<Vec<Connection>>,
    available: Condvar,
    closed: AtomicBool,
}

impl ReadPool {
    fn open(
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
            anchor.verify_path(path)?;
            connections.push(reader);
        }
        Ok(Self {
            idle: Mutex::new(connections),
            available: Condvar::new(),
            closed: AtomicBool::new(false),
        })
    }

    fn acquire(&self) -> Option<Connection> {
        let mut idle = self
            .idle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if self.closed.load(Ordering::Acquire) {
                return None;
            }
            if let Some(connection) = idle.pop() {
                return Some(connection);
            }
            idle = self
                .available
                .wait(idle)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    fn try_acquire(&self) -> Option<Connection> {
        let mut idle = self
            .idle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        idle.pop()
    }

    fn release(&self, connection: Connection) {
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

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let mut idle = self
            .idle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        idle.clear();
        self.available.notify_all();
    }
}

#[derive(Debug, Clone)]
pub struct Database {
    connection: Arc<Mutex<Connection>>,
    read_pool: Option<Arc<ReadPool>>,
    search_reader: Option<Arc<Mutex<Option<Connection>>>>,
    physical_storage: Arc<PhysicalStorage>,
    live_path_anchor: Arc<dyn PathAnchor>,
    image_artifact_root: Option<Arc<PathBuf>>,
    provider_usage: Arc<crate::provider_usage::ProviderUsageStore>,
    artifacts: Arc<crate::artifacts::ArtifactStore>,
    chat_search_index: Arc<crate::chat_search_index::ChatSearchIndex>,
}

impl Database {
    /// Takes the connection the migration brought up to date (after the
    /// app's crash recovery has run on it), applies the connection settings
    /// and storage limits, and opens the bounded read-only pool and chat search reader.
    pub fn open(
        path: &Path,
        connection: Connection,
        live_path_anchor: impl PathAnchor + 'static,
        options: DatabaseOptions,
    ) -> AppResult<Self> {
        connection.pragma_update(None, "journal_mode", "WAL").db()?;
        connection
            .pragma_update(None, "synchronous", "NORMAL")
            .db()?;
        connection.pragma_update(None, "foreign_keys", "ON").db()?;
        connection.pragma_update(None, "busy_timeout", 5_000).db()?;
        connection
            .pragma_update(None, "wal_autocheckpoint", 256)
            .db()?;
        connection
            .pragma_update(None, "journal_size_limit", 8 * 1024 * 1024)
            .db()?;
        let physical_storage = Arc::new(PhysicalStorage::new(path, options.storage_limits));
        physical_storage.configure(&connection)?;
        let is_memory = path == Path::new(":memory:");
        let image_artifact_root = (!is_memory).then(|| {
            Arc::new(
                path.parent()
                    .expect("validated database path")
                    .join("image-artifacts"),
            )
        });
        let provider_usage =
            Arc::new(crate::provider_usage::ProviderUsageStore::open_for_database_path(path)?);
        let artifacts = Arc::new(crate::artifacts::ArtifactStore::open_for_database_path(
            path,
        )?);
        let chat_search_index =
            Arc::new(crate::chat_search_index::ChatSearchIndex::open_for_database_path(path)?);
        let read_pool = if is_memory {
            None
        } else {
            Some(Arc::new(ReadPool::open(
                path,
                &live_path_anchor,
                Duration::from_millis(5_000),
                READ_POOL_SIZE,
            )?))
        };
        let search_reader = if is_memory {
            None
        } else {
            live_path_anchor.verify_path(path)?;
            let reader = Connection::open_with_flags(
                path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                    | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .db()?;
            reader.busy_timeout(options.reader_busy_timeout).db()?;
            reader.pragma_update(None, "query_only", true).db()?;
            live_path_anchor.verify_path(path)?;
            Some(Arc::new(Mutex::new(Some(reader))))
        };
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
            read_pool,
            search_reader,
            physical_storage,
            live_path_anchor: Arc::new(live_path_anchor),
            image_artifact_root,
            provider_usage,
            artifacts,
            chat_search_index,
        })
    }

    /// The native profile directory owning this disk database and its artifacts.
    pub fn profile_directory(&self) -> AppResult<&Path> {
        self.physical_storage
            .path()
            .and_then(Path::parent)
            .ok_or_else(|| {
                sage_core::error::AppError::Unsupported(
                    "private storage needs a disk database".into(),
                )
            })
    }

    pub fn provider_usage(&self) -> &crate::provider_usage::ProviderUsageStore {
        &self.provider_usage
    }

    pub fn artifacts(&self) -> &crate::artifacts::ArtifactStore {
        &self.artifacts
    }

    pub fn chat_search_index(&self) -> &crate::chat_search_index::ChatSearchIndex {
        &self.chat_search_index
    }

    pub fn image_artifact_root(&self) -> AppResult<&Path> {
        self.image_artifact_root
            .as_deref()
            .map(|path| path.as_path())
            .ok_or_else(|| {
                sage_core::error::AppError::Unsupported(
                    "image artifacts need a disk database".into(),
                )
            })
    }

    /// A read-only connection holding an open read transaction, so it keeps
    /// seeing the store as it was at this call while writers go on. Cheap: it
    /// only fixes the WAL snapshot. `None` for an in-memory store.
    pub fn pinned_reader(&self) -> AppResult<Option<Connection>> {
        let Some(path) = self.physical_storage.path() else {
            return Ok(None);
        };
        self.live_path_anchor.verify_path(path)?;
        let reader = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .db()?;
        self.live_path_anchor.verify_path(path)?;
        // A deferred transaction takes its snapshot at the first read.
        reader
            .execute_batch("BEGIN; SELECT count(*) FROM sqlite_schema;")
            .db()?;
        Ok(Some(reader))
    }

    pub fn connection(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.connection
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Borrows a read-only SQLite connection from the bounded read pool so page
    /// loads and status queries never block behind writers. Falls back to the
    /// primary connection for `:memory:` stores or after shutdown.
    pub fn read_connection(&self) -> ReadConnection<'_> {
        if let Some(pool) = self.read_pool.as_deref()
            && let Some(connection) = pool.acquire()
        {
            return ReadConnection(ReadConnectionInner::Pooled {
                pool,
                connection: Some(connection),
            });
        }
        ReadConnection(ReadConnectionInner::Fallback(self.connection()))
    }

    pub fn try_pooled_read_connection(&self) -> Option<ReadConnection<'_>> {
        let pool = self.read_pool.as_deref()?;
        let connection = pool.try_acquire()?;
        Some(ReadConnection(ReadConnectionInner::Pooled {
            pool,
            connection: Some(connection),
        }))
    }

    pub fn chat_search_reader(&self) -> AppResult<Option<SearchReaderGuard<'_>>> {
        let Some(reader) = self.search_reader.as_ref() else {
            return Ok(None);
        };
        let guard = reader.try_lock().map_err(|_| {
            sage_core::error::AppError::ResourceLimit(
                "Chat search is already reading a snapshot".into(),
            )
        })?;
        Ok(guard
            .is_some()
            .then_some(SearchReaderGuard { connection: guard }))
    }

    /// Closes all pooled read-only connections and checkpoints/truncates the WAL
    /// before switching to DELETE mode so clean app exit leaves no `sage.db-wal`.
    pub fn checkpoint_and_close(&self) -> AppResult<()> {
        if let Some(pool) = &self.read_pool {
            pool.close();
        }
        if let Some(reader) = &self.search_reader {
            let mut guard = reader
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.take();
        }
        if self.physical_storage.path().is_some() {
            self.chat_search_index.checkpoint_and_close();
            let connection = self.connection();
            let _: (i64, i64, i64) = connection
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .db()?;
            // Switching journal_mode to DELETE removes `-wal` and `-shm`
            // immediately while the writer handle is still open. Next launch
            // re-enables WAL in `Database::open`.
            let _ = connection.pragma_update(None, "journal_mode", "DELETE");
        }
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub fn connection_ownership_probe(&self) -> std::sync::Weak<Mutex<Connection>> {
        Arc::downgrade(&self.connection)
    }

    /// Whether the physical storage gate holds writes until the WAL
    /// converges.
    #[cfg(feature = "test-support")]
    pub fn storage_recovery_required(&self) -> bool {
        self.physical_storage.recovery_required()
    }

    pub fn write_connection(&self) -> AppResult<WriteConnection<'_>> {
        let connection = self.connection();
        self.physical_storage.admit_write(&connection)?;
        Ok(WriteConnection {
            connection,
            physical_storage: &self.physical_storage,
        })
    }

    #[cfg(any(feature = "test-support", all(windows, feature = "fixture")))]
    pub fn converge_wal_for_observation(&self) -> AppResult<WalConvergenceReceipt> {
        let connection = self.connection();
        self.physical_storage.converge_for_observation(&connection)
    }
}

pub struct WriteConnection<'a> {
    connection: std::sync::MutexGuard<'a, Connection>,
    physical_storage: &'a PhysicalStorage,
}

impl std::ops::Deref for WriteConnection<'_> {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        &self.connection
    }
}

impl std::ops::DerefMut for WriteConnection<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.connection
    }
}

impl Drop for WriteConnection<'_> {
    fn drop(&mut self) {
        self.physical_storage.observe_after_write(&self.connection);
    }
}

pub struct ReadConnection<'a>(ReadConnectionInner<'a>);

enum ReadConnectionInner<'a> {
    Pooled {
        pool: &'a ReadPool,
        connection: Option<Connection>,
    },
    Fallback(std::sync::MutexGuard<'a, Connection>),
}

impl std::ops::Deref for ReadConnection<'_> {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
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
    connection: std::sync::MutexGuard<'a, Option<Connection>>,
}

impl std::ops::Deref for SearchReaderGuard<'_> {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        self.connection.as_ref().expect("search reader present")
    }
}

impl std::ops::DerefMut for SearchReaderGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.connection.as_mut().expect("search reader present")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct Unanchored;

    impl PathAnchor for Unanchored {
        fn verify_path(&self, _path: &Path) -> AppResult<()> {
            Ok(())
        }
    }

    fn options() -> DatabaseOptions {
        DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(250),
            storage_limits: crate::physical_storage::StorageLimits::production(),
        }
    }

    struct Profile(PathBuf);

    impl Profile {
        fn new(name: &str) -> Self {
            let directory = std::env::temp_dir().join(format!(
                "sage-db-{name}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&directory).unwrap();
            Self(directory)
        }

        fn open(&self) -> Database {
            let path = self.0.join("sage.db");
            let connection = Connection::open(&path).unwrap();
            connection
                .execute_batch("CREATE TABLE facts(value INTEGER); INSERT INTO facts VALUES (7);")
                .unwrap();
            Database::open(&path, connection, Unanchored, options()).unwrap()
        }
    }

    impl Drop for Profile {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn read_fact(connection: &Connection) -> i64 {
        connection
            .query_row("SELECT value FROM facts", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn an_in_memory_store_has_no_pooled_reader_and_never_waits_for_the_writer() {
        let database = Database::open(
            Path::new(":memory:"),
            Connection::open_in_memory().unwrap(),
            Unanchored,
            options(),
        )
        .unwrap();
        let writer = database.connection();
        assert!(database.try_pooled_read_connection().is_none());
        assert!(database.try_pooled_read_connection().is_none());
        drop(writer);
    }

    #[test]
    fn pooled_readers_are_read_only_bounded_and_returned_on_drop() {
        let profile = Profile::new("try-pooled");
        let database = profile.open();
        let writer = database.connection();
        let readers: Vec<_> = (0..READ_POOL_SIZE)
            .map(|_| {
                database
                    .try_pooled_read_connection()
                    .expect("idle pooled reader")
            })
            .collect();
        for reader in &readers {
            assert_eq!(read_fact(reader), 7);
            assert!(reader.execute("INSERT INTO facts VALUES (8)", []).is_err());
        }
        assert!(database.try_pooled_read_connection().is_none());
        drop(writer);
        assert!(database.try_pooled_read_connection().is_none());
        drop(readers);
        for _ in 0..2 {
            let reader = database
                .try_pooled_read_connection()
                .expect("returned reader");
            assert_eq!(read_fact(&reader), 7);
        }
        let all: Vec<_> = (0..READ_POOL_SIZE)
            .filter_map(|_| database.try_pooled_read_connection())
            .collect();
        assert_eq!(all.len(), READ_POOL_SIZE);
    }

    #[test]
    fn a_closed_pool_yields_no_reader_while_the_fallback_still_reads() {
        let profile = Profile::new("try-closed");
        let database = profile.open();
        let held = database
            .try_pooled_read_connection()
            .expect("pooled reader");
        database.checkpoint_and_close().unwrap();
        assert!(database.try_pooled_read_connection().is_none());
        drop(held);
        assert!(database.try_pooled_read_connection().is_none());
        assert_eq!(read_fact(&database.read_connection()), 7);
    }
}
