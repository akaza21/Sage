use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::SettingsStore;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS last_seen (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           at INTEGER NOT NULL CHECK (at >= 0)
         ) STRICT;",
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn last_seen(&self) -> AppResult<Option<i64>> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .query_row("SELECT at FROM last_seen WHERE singleton = 1", [], |row| {
                row.get(0)
            })
            .optional()
            .db()
    }

    pub fn set_last_seen(&self, at: i64) -> AppResult<()> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO last_seen(singleton, at) VALUES (1, ?1)
                 ON CONFLICT(singleton) DO UPDATE SET at = excluded.at",
                params![at],
            )
            .db()?;
        Ok(())
    }
}
