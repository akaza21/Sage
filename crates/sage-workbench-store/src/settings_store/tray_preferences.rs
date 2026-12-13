use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::SettingsStore;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS tray_preferences (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           keep_in_tray INTEGER NOT NULL CHECK (keep_in_tray IN (0, 1))
         ) STRICT;",
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn keep_in_tray(&self) -> AppResult<bool> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(connection
            .query_row(
                "SELECT keep_in_tray FROM tray_preferences WHERE singleton = 1",
                [],
                |row| row.get::<_, bool>(0),
            )
            .optional()
            .db()?
            .unwrap_or(true))
    }

    pub fn set_keep_in_tray(&self, enabled: bool) -> AppResult<bool> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO tray_preferences(singleton, keep_in_tray) VALUES (1, ?1)
             ON CONFLICT(singleton) DO UPDATE SET keep_in_tray = excluded.keep_in_tray",
                params![enabled],
            )
            .db()?;
        Ok(enabled)
    }
}
