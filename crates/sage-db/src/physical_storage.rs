#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
use std::sync::Mutex;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

use rusqlite::Connection;
use sage_core::error::{AppError, AppResult};
use sage_core::limits::LIMITS;
#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
use sage_core::sync::lock;

use crate::error::SqliteResultExt;
use crate::metrics::{CheckpointMode, DbMetrics};
use crate::query::Query;

#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
const STAT_COALESCE_INTERVAL: u64 = 16;
#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
const REUSABLE_WAL_RECHECK_WRITES: u64 = 256;

#[cfg(feature = "test-support")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalConvergenceReceipt {
    wal_bytes: u64,
    checkpoint_target_bytes: u64,
    checkpointed: bool,
}

#[cfg(feature = "test-support")]
impl WalConvergenceReceipt {
    pub fn wal_bytes(self) -> u64 {
        self.wal_bytes
    }

    pub fn checkpoint_target_bytes(self) -> u64 {
        self.checkpoint_target_bytes
    }

    pub fn checkpointed(self) -> bool {
        self.checkpointed
    }
}

#[derive(Debug, Clone, Copy)]
pub struct StorageLimits {
    main_bytes: u64,
    checkpoint_bytes: u64,
    wal_hard_bytes: u64,
}

impl StorageLimits {
    pub fn production() -> Self {
        Self {
            main_bytes: LIMITS.migration.live_sqlite_bytes,
            checkpoint_bytes: LIMITS.migration.wal_checkpoint_target_bytes,
            wal_hard_bytes: LIMITS.migration.wal_hard_stop_bytes,
        }
    }

    #[cfg(feature = "test-support")]
    pub fn fixture(main_bytes: u64, checkpoint_bytes: u64, wal_hard_bytes: u64) -> Self {
        Self {
            main_bytes,
            checkpoint_bytes,
            wal_hard_bytes,
        }
    }

    pub fn main_bytes(self) -> u64 {
        self.main_bytes
    }

    pub fn checkpoint_bytes(self) -> u64 {
        self.checkpoint_bytes
    }

    pub fn wal_hard_bytes(self) -> u64 {
        self.wal_hard_bytes
    }
}

/// Physical SQLite page, freelist, and on-disk file size breakdown for Storage Headroom UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalDbSnapshot {
    pub page_size: u64,
    pub page_count: u64,
    pub freelist_count: u64,
    pub main_file_bytes: u64,
    pub wal_file_bytes: u64,
    pub shm_file_bytes: u64,
    pub main_limit_bytes: u64,
    pub wal_target_bytes: u64,
    pub wal_hard_bytes: u64,
}

impl PhysicalDbSnapshot {
    pub fn allocated_db_bytes(self) -> u64 {
        self.page_size.saturating_mul(self.page_count)
    }

    pub fn freelist_bytes(self) -> u64 {
        self.page_size.saturating_mul(self.freelist_count)
    }

    pub fn used_db_bytes(self) -> u64 {
        self.allocated_db_bytes()
            .saturating_sub(self.freelist_bytes())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CheckpointOutcome {
    pub busy: bool,
    pub log_frames: i64,
    pub checkpointed_frames: i64,
}

impl CheckpointOutcome {
    #[cfg(any(test, feature = "store-sql", feature = "test-support"))]
    fn is_fully_checkpointed(self) -> bool {
        !self.busy && self.checkpointed_frames >= self.log_frames
    }
}

#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
#[derive(Debug, Default)]
struct State {
    recovery_required: bool,
    last_main_bytes: u64,
    last_wal_bytes: u64,
    wal_clean_reusable: bool,
    wal_clean_file_bytes: u64,
    writes_since_checkpoint: u64,
    writes_since_main_stat: u64,
}

#[derive(Debug)]
pub(crate) struct PhysicalStorage {
    path: Option<PathBuf>,
    limits: StorageLimits,
    #[cfg(any(test, feature = "store-sql", feature = "test-support"))]
    state: Mutex<State>,
}

impl PhysicalStorage {
    pub(crate) fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    #[cfg(any(test, feature = "store-sql", feature = "test-support"))]
    pub(crate) fn new(path: &Path, limits: StorageLimits) -> Self {
        Self {
            path: (path != Path::new(":memory:")).then(|| path.to_owned()),
            limits,
            state: Mutex::new(State::default()),
        }
    }

    #[cfg(any(test, feature = "store-sql", feature = "test-support"))]
    pub(crate) fn configure(&self, connection: &Connection) -> AppResult<()> {
        let page_size: i64 = connection
            .pragma_query_value(None, "page_size", |row| row.get(0))
            .db()?;
        let page_size = u64::try_from(page_size.max(1)).unwrap_or(1);
        let max_pages =
            i64::try_from((self.limits.main_bytes / page_size).max(1)).map_err(|_| {
                AppError::ResourceLimit("SQLite page limit is not representable".into())
            })?;
        connection
            .pragma_update(None, "max_page_count", max_pages)
            .db()?;
        Ok(())
    }

    pub(crate) fn snapshot(&self, connection: &Connection) -> AppResult<PhysicalDbSnapshot> {
        let page_size = pragma_u64(connection, "page_size")?;
        let page_count = pragma_u64(connection, "page_count")?;
        let freelist_count = pragma_u64(connection, "freelist_count")?;
        let (main_file_bytes, wal_file_bytes, shm_file_bytes) = match self.path.as_deref() {
            Some(path) => (
                fs::metadata(path).map(|m| m.len()).unwrap_or(0),
                sidecar_len(path, "-wal")?,
                sidecar_len(path, "-shm")?,
            ),
            None => (0, 0, 0),
        };
        Ok(PhysicalDbSnapshot {
            page_size,
            page_count,
            freelist_count,
            main_file_bytes,
            wal_file_bytes,
            shm_file_bytes,
            main_limit_bytes: self.limits.main_bytes,
            wal_target_bytes: self.limits.checkpoint_bytes,
            wal_hard_bytes: self.limits.wal_hard_bytes,
        })
    }

    #[cfg(any(test, feature = "store-sql", feature = "test-support"))]
    pub(crate) fn admit_write(
        &self,
        connection: &Connection,
        metrics: &DbMetrics,
    ) -> AppResult<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let mut state = lock(&self.state);
        let meta_start = Instant::now();
        let mut wal = sidecar_len(path, "-wal")?;
        metrics.record_metadata_stat(1);
        let main_near_limit =
            state.last_main_bytes.saturating_mul(10) >= self.limits.main_bytes.saturating_mul(9);
        let needs_main_stat = state.writes_since_main_stat == 0
            || state.writes_since_main_stat >= STAT_COALESCE_INTERVAL
            || state.recovery_required
            || main_near_limit;
        if needs_main_stat {
            state.last_main_bytes = fs::metadata(path)?.len();
            state.writes_since_main_stat = 0;
            metrics.record_metadata_stat(1);
        }
        metrics.record_admit_metadata(meta_start.elapsed());
        metrics.record_wal_file_bytes(wal);

        if state.last_main_bytes > self.limits.main_bytes {
            state.recovery_required = true;
            return storage_limit("SQLite database exceeds its physical limit");
        }

        if wal < self.limits.checkpoint_bytes
            || (state.wal_clean_reusable
                && (wal > state.wal_clean_file_bytes
                    || state.writes_since_checkpoint >= REUSABLE_WAL_RECHECK_WRITES))
        {
            state.wal_clean_reusable = false;
        }

        let needs_passive = state.recovery_required
            || (wal >= self.limits.checkpoint_bytes && !state.wal_clean_reusable);
        if needs_passive {
            let outcome = run_checkpoint(connection, CheckpointMode::Passive, metrics, Some(path))?;
            wal = sidecar_len(path, "-wal")?;
            state.last_main_bytes = fs::metadata(path)?.len();
            state.writes_since_main_stat = 0;
            metrics.record_metadata_stat(2);
            metrics.record_wal_file_bytes(wal);
            if outcome.is_fully_checkpointed()
                && wal >= self.limits.checkpoint_bytes
                && !state.recovery_required
            {
                state.wal_clean_reusable = true;
                state.wal_clean_file_bytes = wal;
                state.writes_since_checkpoint = 0;
            } else {
                state.wal_clean_reusable = false;
            }
        }

        if wal > self.limits.wal_hard_bytes
            || (state.recovery_required && wal > self.limits.checkpoint_bytes)
        {
            let _ = run_checkpoint(connection, CheckpointMode::Truncate, metrics, Some(path))?;
            wal = sidecar_len(path, "-wal")?;
            state.last_main_bytes = fs::metadata(path)?.len();
            state.writes_since_main_stat = 0;
            metrics.record_metadata_stat(2);
            metrics.record_wal_file_bytes(wal);
            if wal <= self.limits.checkpoint_bytes {
                state.wal_clean_reusable = false;
            }
        }

        if wal > self.limits.wal_hard_bytes {
            state.recovery_required = true;
            metrics.record_wal_hard_stop();
            return storage_limit("SQLite WAL exceeded its hard stop; recovery is required");
        }
        if state.recovery_required && wal > self.limits.checkpoint_bytes {
            return storage_limit("SQLite WAL has not converged; recovery is required");
        }
        state.recovery_required = false;
        state.last_wal_bytes = wal;
        state.writes_since_main_stat = state.writes_since_main_stat.saturating_add(1);
        state.writes_since_checkpoint = state.writes_since_checkpoint.saturating_add(1);
        Ok(())
    }

    #[cfg(any(test, feature = "store-sql", feature = "test-support"))]
    pub(crate) fn observe_after_write(&self, connection: &Connection, metrics: &DbMetrics) {
        let Some(path) = &self.path else { return };
        let mut state = lock(&self.state);
        let comfortable = !state.recovery_required
            && !state.wal_clean_reusable
            && state.last_main_bytes.saturating_mul(10) < self.limits.main_bytes.saturating_mul(9)
            && state.last_wal_bytes.saturating_mul(2) < self.limits.checkpoint_bytes
            && state.writes_since_main_stat < STAT_COALESCE_INTERVAL;
        if comfortable {
            return;
        }
        let Ok(wal) = sidecar_len(path, "-wal") else {
            state.recovery_required = true;
            return;
        };
        metrics.record_metadata_stat(1);
        metrics.record_wal_file_bytes(wal);
        state.last_wal_bytes = wal;

        if wal > self.limits.wal_hard_bytes {
            state.recovery_required = true;
            state.wal_clean_reusable = false;
            return;
        }
        if state.wal_clean_reusable {
            if wal <= state.wal_clean_file_bytes
                && state.writes_since_checkpoint < REUSABLE_WAL_RECHECK_WRITES
            {
                return;
            }
            state.wal_clean_reusable = false;
        }
        if wal >= self.limits.checkpoint_bytes
            && let Ok(outcome) =
                run_checkpoint(connection, CheckpointMode::Passive, metrics, Some(path))
        {
            let after = sidecar_len(path, "-wal").unwrap_or(wal);
            metrics.record_metadata_stat(1);
            metrics.record_wal_file_bytes(after);
            state.last_wal_bytes = after;
            if after > self.limits.wal_hard_bytes {
                state.recovery_required = true;
                state.wal_clean_reusable = false;
            } else if outcome.is_fully_checkpointed() && after >= self.limits.checkpoint_bytes {
                state.wal_clean_reusable = true;
                state.wal_clean_file_bytes = after;
                state.writes_since_checkpoint = 0;
            }
        }
    }
}

pub(crate) fn run_checkpoint(
    connection: &Connection,
    mode: CheckpointMode,
    metrics: &DbMetrics,
    db_path: Option<&Path>,
) -> AppResult<CheckpointOutcome> {
    let start = Instant::now();
    let (busy, log_frames, checkpointed_frames): (i64, i64, i64) =
        connection.one(mode.pragma_sql(), [], |row| row.try_into())?;
    let elapsed = start.elapsed();
    let wal_bytes = db_path
        .and_then(|path| sidecar_len(path, "-wal").ok())
        .unwrap_or(0);
    metrics.record_checkpoint(
        mode,
        elapsed,
        busy != 0,
        log_frames,
        checkpointed_frames,
        wal_bytes,
    );
    Ok(CheckpointOutcome {
        busy: busy != 0,
        log_frames,
        checkpointed_frames,
    })
}

fn pragma_u64(connection: &Connection, pragma: &str) -> AppResult<u64> {
    let value: i64 = connection
        .pragma_query_value(None, pragma, |row| row.get(0))
        .db()?;
    Ok(u64::try_from(value.max(0)).unwrap_or(0))
}

fn sidecar_len(path: &Path, suffix: &str) -> AppResult<u64> {
    let mut name = path
        .file_name()
        .ok_or_else(|| AppError::InvalidRequest("Sage database path has no filename".into()))?
        .to_os_string();
    name.push(suffix);
    match fs::metadata(path.with_file_name(name)) {
        Ok(metadata) => Ok(metadata.len()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(error.into()),
    }
}

#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
fn storage_limit<T>(message: &str) -> AppResult<T> {
    Err(AppError::ResourceLimit(message.into()))
}
