//! Test- and benchmark-only deterministic scale fixture generator (#1424).
//!
//! Never modifies production `037` quota ceilings (`512` / `4,096`). Oversized
//! fixtures (>512/project or >4,096 global) mark themselves with
//! `_sage_oversized_scale_fixture` so production `open_migrated_database`
//! refuses to open them.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use rusqlite::{Connection, params};
use sage_core::{
    error::{AppError, AppResult},
    limits::LIMITS,
};
use sage_db::{
    database::{Database, DatabaseOptions},
    error::SqliteResultExt,
    physical_storage::StorageLimits,
};

mod payloads;
mod seed;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectLayout {
    Concentrated,
    Distributed { project_count: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScaleFixtureSpec {
    pub seed: u64,
    pub root_count: usize,
    pub archived_pct: u8,
    pub layout: ProjectLayout,
    pub include_families: bool,
    pub include_payloads: bool,
    pub include_child_snapshots: bool,
    pub sync_summaries: bool,
    pub batch_size: usize,
}

impl ScaleFixtureSpec {
    pub fn metadata_only(seed: u64, root_count: usize, archived_pct: u8) -> Self {
        let per_project = LIMITS.durable.chats_per_project as usize;
        Self {
            seed,
            root_count,
            archived_pct,
            layout: ProjectLayout::Distributed {
                project_count: root_count.div_ceil(per_project).max(1),
            },
            include_families: true,
            include_payloads: false,
            include_child_snapshots: false,
            sync_summaries: true,
            batch_size: 256,
        }
    }

    pub fn full_profile(seed: u64, root_count: usize, archived_pct: u8) -> Self {
        let per_project = LIMITS.durable.chats_per_project as usize;
        Self {
            seed,
            root_count,
            archived_pct,
            layout: ProjectLayout::Distributed {
                project_count: root_count.div_ceil(per_project).max(1),
            },
            include_families: true,
            include_payloads: true,
            include_child_snapshots: true,
            sync_summaries: true,
            batch_size: 256,
        }
    }

    pub fn project_count(&self) -> usize {
        match self.layout {
            ProjectLayout::Concentrated => 1,
            ProjectLayout::Distributed { project_count } => project_count.max(1),
        }
    }

    pub fn requires_oversized_schema(&self) -> bool {
        let approx_total = if self.include_families {
            self.root_count + (self.root_count * 35) / 100
        } else {
            self.root_count
        };
        let per_project = approx_total.div_ceil(self.project_count());
        approx_total > LIMITS.durable.chats_global as usize
            || per_project > LIMITS.durable.chats_per_project as usize
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScaleFixtureReport {
    pub seed: u64,
    pub root_count: usize,
    pub project_count: usize,
    pub total_chats: usize,
    pub active_roots: usize,
    pub archived_roots: usize,
    pub side_chats: usize,
    pub fork_chats: usize,
    pub delegated_chats: usize,
    pub sessions: usize,
    pub turns: usize,
    pub items: usize,
    pub child_transcripts: usize,
    pub logical_item_bytes: u64,
    pub compressible_item_bytes: u64,
    pub incompressible_item_bytes: u64,
    pub physical_db_bytes: u64,
    pub wal_bytes: u64,
    pub seed_ms: u64,
}

/// Storage limits appropriate for opening a scale fixture without touching
/// production defaults (`StorageLimits::production()`).
pub fn fixture_storage_limits() -> StorageLimits {
    StorageLimits::production()
}

/// Creates and seeds a deterministic scale fixture at `path`.
/// Uses the unmodified production schema whenever `spec` fits production limits;
/// otherwise applies the test-only oversized usage tables + marker table that
/// production `open_migrated_database` explicitly rejects.
pub fn build_scale_fixture(
    path: &Path,
    spec: ScaleFixtureSpec,
) -> AppResult<(Database, ScaleFixtureReport)> {
    let started = Instant::now();
    if path != Path::new(":memory:")
        && let Some(parent) = path.parent()
    {
        std::fs::create_dir_all(parent)?;
    }
    let database = if spec.requires_oversized_schema() {
        create_oversized_fixture_database(path, spec.seed, spec.root_count)?
    } else {
        crate::open_migrated_database(
            path,
            DatabaseOptions {
                reader_busy_timeout: Duration::from_millis(500),
                storage_limits: StorageLimits::production(),
            },
        )?
    };
    let mut report = seed::seed_into_database(&database, spec)?;
    if spec.sync_summaries {
        crate::backfill_thread_summaries_to_completion(&database, 256)
            .map_err(|e| AppError::InvalidRequest(format!("summary backfill failed: {e}")))?;
        while crate::sync_dirty_thread_summaries(&database, 256)
            .map_err(|e| AppError::InvalidRequest(format!("summary sync failed: {e}")))?
            > 0
        {}
    }
    if path != Path::new(":memory:") {
        let conn = database.connection();
        let _: (i64, i64, i64) = conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.try_into())
            .db()?;
        drop(conn);
        report.physical_db_bytes = std::fs::metadata(path).map_or(0, |m| m.len());
        let wal = Path::new(&format!("{}-wal", path.display())).to_path_buf();
        report.wal_bytes = std::fs::metadata(wal).map_or(0, |m| m.len());
    }
    report.seed_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
    Ok((database, report))
}

/// Reopens an existing oversized scale fixture database created by
/// `build_scale_fixture`. Refuses databases without the test-only
/// `_sage_oversized_scale_fixture` marker.
pub fn open_oversized_fixture_database(path: &Path) -> AppResult<Database> {
    let connection = if path == Path::new(":memory:") {
        return Err(AppError::InvalidRequest(
            "cannot reopen in-memory oversized fixture".into(),
        ));
    } else {
        Connection::open(path).db()?
    };
    let has_marker: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='_sage_oversized_scale_fixture')",
            [],
            |row| row.get(0),
        )
        .db()?;
    if !has_marker {
        return Err(AppError::InvalidRequest(
            "database is not an oversized scale fixture".into(),
        ));
    }
    Database::open(
        path,
        connection,
        FixturePathAnchor,
        DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: fixture_storage_limits(),
        },
    )
}

fn create_oversized_fixture_database(
    path: &Path,
    seed: u64,
    root_count: usize,
) -> AppResult<Database> {
    let (connection, live_anchor) = crate::open_or_migrate(path)?.into_parts();
    widen_usage_tables_for_fixture(&connection, seed, root_count)?;
    Database::open(
        path,
        connection,
        live_anchor,
        DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: fixture_storage_limits(),
        },
    )
}

fn widen_usage_tables_for_fixture(
    connection: &Connection,
    seed: u64,
    root_count: usize,
) -> AppResult<()> {
    connection.pragma_update(None, "foreign_keys", false).db()?;
    connection
        .pragma_update(None, "legacy_alter_table", true)
        .db()?;
    let res = connection
        .execute_batch(
            "CREATE TABLE _sage_oversized_scale_fixture (
               seed INTEGER PRIMARY KEY,
               root_count INTEGER NOT NULL
             ) STRICT;
             CREATE TABLE acp_project_usage_fixture (
               project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE RESTRICT,
               chat_count INTEGER NOT NULL CHECK (chat_count >= 0),
               session_count INTEGER NOT NULL CHECK (session_count >= 0),
               turn_count INTEGER NOT NULL CHECK (turn_count >= 0),
               item_count INTEGER NOT NULL CHECK (item_count >= 0),
               fact_count INTEGER NOT NULL CHECK (fact_count >= 0),
               payload_bytes INTEGER NOT NULL CHECK (payload_bytes >= 0),
               revision INTEGER NOT NULL CHECK (revision >= 0)
             ) STRICT;
             INSERT INTO acp_project_usage_fixture SELECT * FROM acp_project_usage;
             DROP TABLE acp_project_usage;
             ALTER TABLE acp_project_usage_fixture RENAME TO acp_project_usage;
             CREATE TABLE acp_store_usage_fixture (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               chat_count INTEGER NOT NULL CHECK (chat_count >= 0),
               session_count INTEGER NOT NULL CHECK (session_count >= 0),
               turn_count INTEGER NOT NULL CHECK (turn_count >= 0),
               item_count INTEGER NOT NULL CHECK (item_count >= 0),
               item_bytes INTEGER NOT NULL CHECK (item_bytes >= 0),
               fact_count INTEGER NOT NULL CHECK (fact_count >= 0),
               fact_bytes INTEGER NOT NULL CHECK (fact_bytes >= 0),
               shared_payload_bytes INTEGER NOT NULL CHECK (shared_payload_bytes >= 0),
               revision INTEGER NOT NULL CHECK (revision >= 0)
             ) STRICT;
             INSERT INTO acp_store_usage_fixture SELECT * FROM acp_store_usage;
             DROP TABLE acp_store_usage;
             ALTER TABLE acp_store_usage_fixture RENAME TO acp_store_usage;",
        )
        .db();
    let _ = connection.pragma_update(None, "legacy_alter_table", false);
    let _ = connection.pragma_update(None, "foreign_keys", true);
    res?;
    connection
        .execute(
            "INSERT INTO _sage_oversized_scale_fixture(seed, root_count) VALUES (?1, ?2)",
            params![seed as i64, root_count as i64],
        )
        .db()?;
    Ok(())
}

#[derive(Debug)]
struct FixturePathAnchor;

impl sage_db::database::PathAnchor for FixturePathAnchor {
    fn verify_path(&self, _path: &Path) -> AppResult<()> {
        Ok(())
    }
}
