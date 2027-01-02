//! Coalesced shutdown checkpointing and non-pinning read helpers for `Database`.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_core::sync::lock;

use crate::{
    artifacts::ArtifactStore,
    chat_search_index::ChatSearchIndex,
    error::SqliteResultExt,
    metrics::{CheckpointMode, DbMetrics},
    physical_storage::{PhysicalStorage, run_checkpoint},
    provider_usage::ProviderUsageStore,
    read_pool::{PathAnchor, ReadPool},
};

/// Summary returned by coalesced shutdown checkpointing across `sage.db` and its sidecars.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShutdownCheckpointReport {
    pub readers_drained: bool,
    pub main_wal_busy: bool,
    pub main_wal_log_frames: i64,
    pub main_wal_checkpointed_frames: i64,
    pub chat_search_wal_busy: bool,
    pub provider_usage_wal_busy: bool,
    pub artifacts_wal_busy: bool,
}

pub(crate) struct ShutdownContext<'a> {
    pub connection: &'a Mutex<Connection>,
    pub read_pool: Option<&'a ReadPool>,
    pub search_reader: Option<&'a Mutex<Option<Connection>>>,
    pub physical_storage: &'a PhysicalStorage,
    pub provider_usage: &'a ProviderUsageStore,
    pub artifacts: &'a ArtifactStore,
    pub chat_search_index: &'a ChatSearchIndex,
    pub write_generation: &'a AtomicU64,
    pub metrics: &'a DbMetrics,
    pub last_shutdown: &'a Mutex<Option<(u64, ShutdownCheckpointReport)>>,
}

pub(crate) fn checkpoint_and_close_within(
    ctx: ShutdownContext<'_>,
    reader_drain_timeout: Duration,
) -> AppResult<ShutdownCheckpointReport> {
    let current_gen = ctx.write_generation.load(Ordering::Acquire);
    if let Some((saved_gen, report)) = *lock(ctx.last_shutdown)
        && saved_gen == current_gen
    {
        return Ok(report);
    }
    let readers_drained = match ctx.read_pool {
        Some(pool) => pool.close_within(reader_drain_timeout),
        None => true,
    };
    if let Some(reader) = ctx.search_reader {
        lock(reader).take();
    }
    let mut report = ShutdownCheckpointReport {
        readers_drained,
        main_wal_busy: false,
        main_wal_log_frames: 0,
        main_wal_checkpointed_frames: 0,
        chat_search_wal_busy: false,
        provider_usage_wal_busy: false,
        artifacts_wal_busy: false,
    };
    if let Some(path) = ctx.physical_storage.path() {
        report.chat_search_wal_busy = !ctx.chat_search_index.checkpoint_and_close_checked();
        report.provider_usage_wal_busy = !ctx.provider_usage.checkpoint_and_close();
        report.artifacts_wal_busy = !ctx.artifacts.checkpoint_and_close();
        let connection = lock(ctx.connection);
        let outcome = run_checkpoint(
            &connection,
            CheckpointMode::Truncate,
            ctx.metrics,
            Some(path),
        )?;
        report.main_wal_busy = outcome.busy;
        report.main_wal_log_frames = outcome.log_frames;
        report.main_wal_checkpointed_frames = outcome.checkpointed_frames;
        // Switching journal_mode to DELETE removes `-wal` and `-shm`
        // immediately while the writer handle is still open. Next launch
        // re-enables WAL in `Database::open`.
        let _ = connection.pragma_update(None, "journal_mode", "DELETE");
    }
    let final_gen = ctx.write_generation.load(Ordering::Acquire);
    *lock(ctx.last_shutdown) = Some((final_gen, report));
    Ok(report)
}

pub(crate) fn with_read_only_connection<T>(
    connection: &Mutex<Connection>,
    read_pool: Option<&ReadPool>,
    physical_storage: &PhysicalStorage,
    live_path_anchor: &dyn PathAnchor,
    f: impl FnOnce(&Connection) -> AppResult<T>,
) -> AppResult<T> {
    if let Some(pool) = read_pool
        && let Some(conn) = pool.try_acquire()
    {
        struct PoolReturn<'a>(&'a ReadPool, Option<Connection>);
        impl Drop for PoolReturn<'_> {
            fn drop(&mut self) {
                if let Some(conn) = self.1.take() {
                    self.0.release(conn);
                }
            }
        }
        let guard = PoolReturn(pool, Some(conn));
        return f(guard.1.as_ref().expect("pooled connection present"));
    }
    if let Some(path) = physical_storage.path() {
        live_path_anchor.verify_path(path)?;
        let reader = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .db()?;
        reader.pragma_update(None, "query_only", true).db()?;
        live_path_anchor.verify_path(path)?;
        return f(&reader);
    }
    let guard = lock(connection);
    f(&guard)
}
