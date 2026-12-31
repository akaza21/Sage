#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
use std::time::Instant;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use rusqlite::Connection;
#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
use rusqlite::Transaction;
#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
use sage_core::error::AppError;
use sage_core::error::AppResult;
#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
use sage_core::sync::lock;

#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
use crate::database_guards::ReadConnectionInner;
#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
pub use crate::database_guards::{ReadConnection, SearchReaderGuard, WriteConnection};
pub use crate::database_lifecycle::ShutdownCheckpointReport;
use crate::database_lifecycle::{self, ShutdownContext};
#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
use crate::error::SqliteResultExt;
pub use crate::read_pool::PathAnchor;
#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
pub use crate::read_pool::READ_POOL_ACQUIRE_TIMEOUT;
#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
use crate::read_pool::READ_POOL_SIZE;
use crate::read_pool::ReadPool;
use crate::{
    metrics::{DbMetrics, DbMetricsSnapshot},
    physical_storage::{PhysicalDbSnapshot, PhysicalStorage, StorageLimits},
};

/// Default bounded wait for active pooled readers to finish before final WAL truncate.
pub const DEFAULT_SHUTDOWN_READER_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);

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
    write_generation: Arc<AtomicU64>,
    items_change_epoch: Arc<AtomicU64>,
    metrics: Arc<DbMetrics>,
    last_shutdown: Arc<Mutex<Option<(u64, ShutdownCheckpointReport)>>>,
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
        connection.set_prepared_statement_cache_capacity(64);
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
            write_generation: Arc::new(AtomicU64::new(0)),
            items_change_epoch: Arc::new(AtomicU64::new(0)),
            metrics: Arc::new(DbMetrics::default()),
            last_shutdown: Arc::new(Mutex::new(None)),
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

    /// Monotonic counter incremented on every committed mutation through `Database::change`
    /// or mutating `WriteConnection` drop (used by remote Bootstrap fast-path validation).
    pub fn write_generation(&self) -> u64 {
        self.write_generation.load(Ordering::Acquire)
    }

    /// Explicitly advances `write_generation` for callers mutating via raw handles.
    pub fn bump_write_generation(&self) -> u64 {
        self.write_generation.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// Monotonic counter bumped when chat-searchable item rows change.
    pub fn items_change_epoch(&self) -> u64 {
        self.items_change_epoch.load(Ordering::Acquire)
    }

    pub fn bump_items_change_epoch(&self) -> u64 {
        self.items_change_epoch.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub fn metrics(&self) -> &DbMetrics {
        &self.metrics
    }

    pub fn metrics_snapshot(&self) -> DbMetricsSnapshot {
        self.metrics.snapshot()
    }

    /// Returns a read-only physical page, freelist, and file-size snapshot without
    /// acquiring the writer mutex when a pooled reader is available.
    pub fn physical_snapshot(&self) -> AppResult<PhysicalDbSnapshot> {
        database_lifecycle::with_read_only_connection(
            &self.connection,
            self.read_pool.as_deref(),
            &self.physical_storage,
            self.live_path_anchor.as_ref(),
            |conn| self.physical_storage.snapshot(conn),
        )
    }

    /// Drains pooled read-only connections and checkpoints/truncates the WAL on
    /// `sage.db` and all sidecar databases before switching to DELETE mode.
    pub fn checkpoint_and_close(&self) -> AppResult<()> {
        self.checkpoint_and_close_within(DEFAULT_SHUTDOWN_READER_DRAIN_TIMEOUT)?;
        Ok(())
    }

    /// Coalesced shutdown checkpoint helper with an explicit bounded reader-drain
    /// timeout, returning per-database busy/frame telemetry.
    pub fn checkpoint_and_close_within(
        &self,
        reader_drain_timeout: Duration,
    ) -> AppResult<ShutdownCheckpointReport> {
        database_lifecycle::checkpoint_and_close_within(
            ShutdownContext {
                connection: &self.connection,
                read_pool: self.read_pool.as_deref(),
                search_reader: self.search_reader.as_deref(),
                physical_storage: &self.physical_storage,
                provider_usage: &self.provider_usage,
                artifacts: &self.artifacts,
                chat_search_index: &self.chat_search_index,
                write_generation: &self.write_generation,
                metrics: &self.metrics,
                last_shutdown: &self.last_shutdown,
            },
            reader_drain_timeout,
        )
    }

    /// Backfills `provider-usage.db` from `sage.db` without holding a long-lived
    /// read transaction open across writes (preventing WAL checkpoint pinning).
    pub fn backfill_provider_usage(&self, now_ms: i64) {
        if self.provider_usage.has_recorded_spend().unwrap_or(true) {
            return;
        }
        let Ok(collected) = database_lifecycle::with_read_only_connection(
            &self.connection,
            self.read_pool.as_deref(),
            &self.physical_storage,
            self.live_path_anchor.as_ref(),
            |conn| {
                crate::provider_usage::ProviderUsageStore::collect_backfill_inputs_from(
                    conn, now_ms,
                )
            },
        ) else {
            return;
        };
        if !collected.is_empty() {
            let _ = self.provider_usage.apply_backfill_inputs(&collected);
        }
    }
}

#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
impl Database {
    fn lock_connection(&self) -> std::sync::MutexGuard<'_, Connection> {
        lock(&self.connection)
    }

    pub fn connection(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.lock_connection()
    }

    pub fn read_connection(&self) -> ReadConnection<'_> {
        let start = Instant::now();
        if let Some(pool) = self.read_pool.as_deref()
            && let Ok(Some(connection)) = pool.acquire_within(READ_POOL_ACQUIRE_TIMEOUT)
        {
            self.metrics.record_read_acquire(start.elapsed(), false);
            return ReadConnection {
                inner: ReadConnectionInner::Pooled {
                    pool,
                    connection: Some(connection),
                },
                metrics: &self.metrics,
                acquired_at: Instant::now(),
            };
        }
        let guard = self.lock_connection();
        self.metrics.record_read_acquire(start.elapsed(), true);
        ReadConnection {
            inner: ReadConnectionInner::Fallback(guard),
            metrics: &self.metrics,
            acquired_at: Instant::now(),
        }
    }

    /// Acquires a pooled read-only connection within `timeout`, returning a clean
    /// `ResourceLimit` busy error instead of waiting indefinitely when the pool is saturated.
    pub fn read_connection_timeout(&self, timeout: Duration) -> AppResult<ReadConnection<'_>> {
        let start = Instant::now();
        if let Some(pool) = self.read_pool.as_deref() {
            match pool.acquire_within(timeout) {
                Ok(Some(connection)) => {
                    self.metrics.record_read_acquire(start.elapsed(), false);
                    return Ok(ReadConnection {
                        inner: ReadConnectionInner::Pooled {
                            pool,
                            connection: Some(connection),
                        },
                        metrics: &self.metrics,
                        acquired_at: Instant::now(),
                    });
                }
                Ok(None) => {}
                Err(err) => {
                    self.metrics.record_read_timeout(start.elapsed());
                    return Err(err);
                }
            }
        }
        let guard = self.lock_connection();
        self.metrics.record_read_acquire(start.elapsed(), true);
        Ok(ReadConnection {
            inner: ReadConnectionInner::Fallback(guard),
            metrics: &self.metrics,
            acquired_at: Instant::now(),
        })
    }

    pub fn try_pooled_read_connection(&self) -> Option<ReadConnection<'_>> {
        let pool = self.read_pool.as_deref()?;
        let connection = pool.try_acquire()?;
        self.metrics.record_read_acquire(Duration::ZERO, false);
        Some(ReadConnection {
            inner: ReadConnectionInner::Pooled {
                pool,
                connection: Some(connection),
            },
            metrics: &self.metrics,
            acquired_at: Instant::now(),
        })
    }

    pub fn checked_out_read_connections(&self) -> usize {
        self.read_pool.as_deref().map_or(0, ReadPool::checked_out)
    }

    pub fn chat_search_reader(&self) -> Option<SearchReaderGuard<'_>> {
        let connection = lock(self.search_reader.as_ref()?);
        connection
            .is_some()
            .then_some(SearchReaderGuard { connection })
    }

    pub fn write_connection(&self) -> AppResult<WriteConnection<'_>> {
        let lock_start = Instant::now();
        let connection = self.lock_connection();
        self.metrics.record_write_acquire(lock_start.elapsed());
        self.physical_storage
            .admit_write(&connection, &self.metrics)?;
        let start_total_changes = connection.total_changes();
        Ok(WriteConnection {
            connection,
            physical_storage: &self.physical_storage,
            metrics: &self.metrics,
            write_generation: &self.write_generation,
            acquired_at: Instant::now(),
            start_total_changes,
            generation_bumped: false,
        })
    }

    pub fn change<T, E: From<AppError>>(
        &self,
        change: impl FnOnce(&Transaction<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut connection = self.write_connection()?;
        // `Database::change` owns generation advancement so a rolled-back
        // transaction does not spuriously bump `write_generation` on guard drop.
        connection.mark_generation_bumped();
        let exec_start = Instant::now();
        let transaction = connection.transaction().db()?;
        let changed = change(&transaction)?;
        self.metrics.record_sql_exec(exec_start.elapsed());
        let commit_start = Instant::now();
        transaction.commit().db()?;
        self.metrics.record_commit(commit_start.elapsed());
        self.write_generation.fetch_add(1, Ordering::AcqRel);
        Ok(changed)
    }
}
