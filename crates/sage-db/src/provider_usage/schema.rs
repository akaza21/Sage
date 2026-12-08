use std::path::Path;

use rusqlite::Connection;
use sage_core::error::AppResult;

use crate::error::SqliteResultExt;
use sage_core::files::reject_path_alias;

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS harness_quota_snapshots (
  harness_id TEXT PRIMARY KEY,
  plan TEXT,
  limit_reached INTEGER NOT NULL DEFAULT 0,
  remaining_credits REAL,
  updated_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS harness_quota_windows (
  harness_id TEXT NOT NULL,
  window_minutes INTEGER NOT NULL,
  label TEXT NOT NULL DEFAULT '',
  used_percent REAL NOT NULL,
  resets_at_ms INTEGER,
  updated_at_ms INTEGER NOT NULL,
  PRIMARY KEY (harness_id, window_minutes, label),
  FOREIGN KEY (harness_id) REFERENCES harness_quota_snapshots(harness_id) ON DELETE CASCADE
) STRICT;

CREATE TABLE IF NOT EXISTS provider_turn_spend (
  session_id TEXT NOT NULL,
  runtime_epoch INTEGER NOT NULL DEFAULT 0,
  turn_id TEXT NOT NULL,
  harness_id TEXT NOT NULL,
  provider_id TEXT NOT NULL,
  model_id TEXT,
  input_tokens INTEGER NOT NULL DEFAULT 0,
  output_tokens INTEGER NOT NULL DEFAULT 0,
  cache_read_tokens INTEGER NOT NULL DEFAULT 0,
  cache_write_tokens INTEGER NOT NULL DEFAULT 0,
  cost_usd REAL NOT NULL DEFAULT 0.0,
  recorded_at_ms INTEGER NOT NULL,
  PRIMARY KEY (session_id, runtime_epoch, turn_id)
) STRICT;

CREATE INDEX IF NOT EXISTS idx_provider_turn_spend_recorded_at
  ON provider_turn_spend(recorded_at_ms DESC);

CREATE TABLE IF NOT EXISTS provider_spend_budgets (
  provider_id TEXT PRIMARY KEY,
  daily_usd_cap REAL,
  weekly_usd_cap REAL,
  updated_at_ms INTEGER NOT NULL
) STRICT;
"#;

pub(super) fn reject_sidecar_aliases(usage_path: &Path) -> AppResult<()> {
    reject_path_alias(usage_path)?;
    if let Some(name) = usage_path.file_name().and_then(|value| value.to_str()) {
        for suffix in ["-wal", "-shm"] {
            reject_path_alias(&usage_path.with_file_name(format!("{name}{suffix}")))?;
        }
    }
    Ok(())
}

pub(super) fn configure_connection(connection: &Connection) -> AppResult<()> {
    connection.pragma_update(None, "journal_mode", "WAL").db()?;
    connection
        .pragma_update(None, "synchronous", "NORMAL")
        .db()?;
    connection.pragma_update(None, "foreign_keys", "ON").db()?;
    connection.pragma_update(None, "busy_timeout", 5_000).db()?;
    connection.pragma_update(None, "cache_size", -512).db()?;
    connection
        .pragma_update(None, "wal_autocheckpoint", 256)
        .db()?;
    connection
        .pragma_update(None, "journal_size_limit", 8 * 1024 * 1024)
        .db()?;
    connection.execute_batch(SCHEMA_SQL).db()?;
    migrate_quota_window_labels(connection)?;
    migrate_quota_credits(connection)?;
    Ok(())
}

fn migrate_quota_window_labels(connection: &Connection) -> AppResult<()> {
    let mut stmt = connection
        .prepare("PRAGMA table_info(harness_quota_windows)")
        .db()?;
    let has_label = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .db()?
        .filter_map(Result::ok)
        .any(|col| col == "label");
    drop(stmt);
    if has_label {
        return Ok(());
    }
    connection
        .execute_batch(
            "BEGIN IMMEDIATE;
             CREATE TABLE harness_quota_windows_v2 (
               harness_id TEXT NOT NULL,
               window_minutes INTEGER NOT NULL,
               label TEXT NOT NULL DEFAULT '',
               used_percent REAL NOT NULL,
               resets_at_ms INTEGER,
               updated_at_ms INTEGER NOT NULL,
               PRIMARY KEY (harness_id, window_minutes, label),
               FOREIGN KEY (harness_id) REFERENCES harness_quota_snapshots(harness_id) ON DELETE CASCADE
             ) STRICT;
             INSERT INTO harness_quota_windows_v2(
               harness_id, window_minutes, label, used_percent, resets_at_ms, updated_at_ms
             )
             SELECT harness_id, window_minutes, '', used_percent, resets_at_ms, updated_at_ms
             FROM harness_quota_windows;
             DROP TABLE harness_quota_windows;
             ALTER TABLE harness_quota_windows_v2 RENAME TO harness_quota_windows;
             COMMIT;",
        )
        .db()?;
    Ok(())
}

fn migrate_quota_credits(connection: &Connection) -> AppResult<()> {
    let mut stmt = connection
        .prepare("PRAGMA table_info(harness_quota_snapshots)")
        .db()?;
    let has_credits = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .db()?
        .filter_map(Result::ok)
        .any(|col| col == "remaining_credits");
    drop(stmt);
    if has_credits {
        return Ok(());
    }
    connection
        .execute_batch("ALTER TABLE harness_quota_snapshots ADD COLUMN remaining_credits REAL;")
        .db()?;
    Ok(())
}
