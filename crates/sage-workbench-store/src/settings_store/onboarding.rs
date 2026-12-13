use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::SettingsStore;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS onboarding_state (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           completed INTEGER NOT NULL DEFAULT 0 CHECK (completed IN (0, 1))
         ) STRICT;",
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn onboarding_completed(&self) -> AppResult<bool> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stored: Option<i64> = connection
            .query_row(
                "SELECT completed FROM onboarding_state WHERE singleton = 1",
                [],
                |row| row.get(0),
            )
            .optional()
            .db()?;
        Ok(stored.unwrap_or(0) != 0)
    }

    pub fn set_onboarding_completed(&self, completed: bool) -> AppResult<bool> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO onboarding_state(singleton, completed) VALUES (1, ?1)
                 ON CONFLICT(singleton) DO UPDATE SET completed = excluded.completed",
                params![i64::from(completed)],
            )
            .db()?;
        Ok(completed)
    }
}
