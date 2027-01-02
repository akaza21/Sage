use std::collections::BTreeSet;

use rusqlite::{Connection, params};
use sage_core::error::{AppError, AppResult};
use sage_db::query::Query;

use super::SettingsStore;
use super::single_row::SingleRow;

/// Upper bound on persisted dismissed contextual tip IDs in `settings.db`.
pub const MAX_DISMISSED_WALKTHROUGH_TIPS: usize = 64;
const MAX_TIP_ID_BYTES: usize = 128;

const STATE_ROW: SingleRow = SingleRow {
    table: "walkthrough_state",
    columns: &["completed"],
};

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS walkthrough_state (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           completed INTEGER NOT NULL DEFAULT 0 CHECK (completed IN (0, 1))
         ) STRICT;
         CREATE TABLE IF NOT EXISTS walkthrough_dismissed_tips (
           tip_id TEXT PRIMARY KEY CHECK (length(tip_id) > 0 AND length(tip_id) <= 128)
         ) STRICT;",
    )
}

fn validate_tip_id(tip_id: &str) -> AppResult<&str> {
    let trimmed = tip_id.trim();
    if trimmed.is_empty() || trimmed != tip_id || trimmed.len() > MAX_TIP_ID_BYTES {
        return Err(AppError::InvalidRequest(
            "invalid walkthrough tip identifier".into(),
        ));
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(AppError::InvalidRequest(
            "walkthrough tip identifier must use ASCII letters, digits, '_', '-', or '.'".into(),
        ));
    }
    Ok(trimmed)
}

impl SettingsStore {
    /// Returns whether the initial Quick Tour has been completed or skipped.
    pub fn walkthrough_completed(&self) -> AppResult<bool> {
        let conn = self.read_connection();
        let stored = STATE_ROW.read(&conn, |row| row.get(0))?;
        Ok(stored.unwrap_or(false))
    }

    /// Persists whether the initial Quick Tour has been completed or skipped.
    pub fn set_walkthrough_completed(&self, completed: bool) -> AppResult<bool> {
        STATE_ROW.save(&self.lock(), [completed])?;
        Ok(completed)
    }

    /// Returns all dismissed contextual walkthrough tip identifiers.
    pub fn dismissed_walkthrough_tips(&self) -> AppResult<BTreeSet<String>> {
        let conn = self.read_connection();
        let rows: Vec<String> = conn.values(
            "SELECT tip_id FROM walkthrough_dismissed_tips ORDER BY tip_id ASC",
            [],
        )?;
        Ok(rows.into_iter().collect())
    }

    /// Returns whether a specific contextual walkthrough tip has already been dismissed.
    pub fn is_walkthrough_tip_dismissed(&self, tip_id: &str) -> AppResult<bool> {
        let tip_id = validate_tip_id(tip_id)?;
        let conn = self.read_connection();
        let found: Option<i64> = conn.maybe(
            "SELECT 1 FROM walkthrough_dismissed_tips WHERE tip_id = ?1",
            [tip_id],
            |row| row.get(0),
        )?;
        Ok(found.is_some())
    }

    /// Permanently records a contextual walkthrough tip as dismissed (idempotent, bounded).
    pub fn dismiss_walkthrough_tip(&self, tip_id: &str) -> AppResult<()> {
        let tip_id = validate_tip_id(tip_id)?;
        self.change(|tx| {
            let exists: Option<i64> = tx.maybe(
                "SELECT 1 FROM walkthrough_dismissed_tips WHERE tip_id = ?1",
                [tip_id],
                |row| row.get(0),
            )?;
            if exists.is_some() {
                return Ok(());
            }
            let count: i64 = tx.one(
                "SELECT COUNT(*) FROM walkthrough_dismissed_tips",
                [],
                |row| row.get(0),
            )?;
            if usize::try_from(count).unwrap_or(usize::MAX) >= MAX_DISMISSED_WALKTHROUGH_TIPS {
                return Err(AppError::ResourceLimit(
                    "dismissed walkthrough tips limit reached".into(),
                ));
            }
            tx.run(
                "INSERT OR IGNORE INTO walkthrough_dismissed_tips(tip_id) VALUES (?1)",
                params![tip_id],
            )?;
            Ok(())
        })
    }

    /// Resets both `walkthrough_completed` and all dismissed contextual tips.
    pub fn reset_walkthrough_state(&self) -> AppResult<()> {
        self.change(|tx| {
            STATE_ROW.save(tx, [false])?;
            tx.run("DELETE FROM walkthrough_dismissed_tips", [])?;
            Ok(())
        })
    }
}
