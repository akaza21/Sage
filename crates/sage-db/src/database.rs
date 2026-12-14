use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use rusqlite::Connection;
use sage_core::error::AppResult;

pub use crate::read_pool::PathAnchor;
#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
pub use crate::read_pool::READ_POOL_ACQUIRE_TIMEOUT;
#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
use crate::read_pool::READ_POOL_SIZE;
use crate::read_pool::ReadPool;

#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
use crate::database_guards::ReadConnectionInner;
#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
pub use crate::database_guards::{
    PinnedReader, ReadConnection, SearchReaderGuard, WriteConnection,
};
#[cfg(any(feature = "test-support", all(windows, feature = "fixture")))]
use crate::physical_storage::WalConvergenceReceipt;
use crate::{
    error::SqliteResultExt,
    physical_storage::{PhysicalStorage, StorageLimits},
};

/// How `Database::open` sets up the connections it hands out.
#[derive(Debug, Clone, Copy)]
pub struct DatabaseOptions {
    /// How long the chat search reader waits for a writer's lock.
    pub reader_busy_timeout: Duration,
    pub storage_limits: StorageLimits,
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
    #[cfg(any(test, feature = "store-sql", feature = "test-support"))]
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
        connection.pragma_update(None, "cache_size", -1024).db()?;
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
            reader.pragma_update(None, "cache_size", -1024).db()?;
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

    pub fn shrink_memory(&self) {
        if let Ok(conn) = self.connection.try_lock() {
            let _ = conn.execute_batch("PRAGMA shrink_memory;");
        }
        if let Some(pool) = &self.read_pool {
            pool.shrink_memory();
        }
        if let Some(reader) = &self.search_reader
            && let Ok(guard) = reader.try_lock()
            && let Some(conn) = guard.as_ref()
        {
            let _ = conn.execute_batch("PRAGMA shrink_memory;");
        }
        self.provider_usage.shrink_memory();
        self.artifacts.shrink_memory();
        self.chat_search_index.shrink_memory();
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
            let connection = self.lock_connection();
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

    #[cfg(any(feature = "test-support", all(windows, feature = "fixture")))]
    pub fn converge_wal_for_observation(&self) -> AppResult<WalConvergenceReceipt> {
        let connection = self.lock_connection();
        self.physical_storage.converge_for_observation(&connection)
    }

    pub fn backfill_provider_usage(&self, now_ms: i64) {
        let Ok(pinned) = self.open_pinned_connection() else {
            return;
        };
        let guard;
        let conn = match &pinned {
            Some(reader) => reader,
            None => {
                guard = self.lock_connection();
                &*guard
            }
        };
        let _ = self
            .provider_usage
            .backfill_from_sage_connection(conn, now_ms);
    }

    fn open_pinned_connection(&self) -> AppResult<Option<Connection>> {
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
        reader
            .execute_batch("BEGIN; SELECT count(*) FROM sqlite_schema;")
            .db()?;
        Ok(Some(reader))
    }

    fn lock_connection(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.connection
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
impl Database {
    pub fn pinned_reader(&self) -> AppResult<Option<PinnedReader>> {
        Ok(self.open_pinned_connection()?.map(PinnedReader))
    }

    pub fn connection(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.lock_connection()
    }

    pub fn read_connection(&self) -> ReadConnection<'_> {
        if let Some(pool) = self.read_pool.as_deref()
            && let Ok(Some(connection)) = pool.acquire_within(READ_POOL_ACQUIRE_TIMEOUT)
        {
            return ReadConnection(ReadConnectionInner::Pooled {
                pool,
                connection: Some(connection),
            });
        }
        ReadConnection(ReadConnectionInner::Fallback(self.lock_connection()))
    }

    /// Acquires a pooled read-only connection within `timeout`, returning a clean
    /// `ResourceLimit` busy error instead of waiting indefinitely when the pool is saturated.
    pub fn read_connection_timeout(&self, timeout: Duration) -> AppResult<ReadConnection<'_>> {
        if let Some(pool) = self.read_pool.as_deref()
            && let Some(connection) = pool.acquire_within(timeout)?
        {
            return Ok(ReadConnection(ReadConnectionInner::Pooled {
                pool,
                connection: Some(connection),
            }));
        }
        Ok(ReadConnection(ReadConnectionInner::Fallback(
            self.lock_connection(),
        )))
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

    pub fn write_connection(&self) -> AppResult<WriteConnection<'_>> {
        let connection = self.lock_connection();
        self.physical_storage.admit_write(&connection)?;
        Ok(WriteConnection {
            connection,
            physical_storage: &self.physical_storage,
        })
    }
}
