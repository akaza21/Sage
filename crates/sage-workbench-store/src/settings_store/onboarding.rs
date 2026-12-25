use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::query::Query;

use super::SettingsStore;
use super::single_row::SingleRow;

const ROW: SingleRow = SingleRow {
    table: "onboarding_state",
    columns: &["completed"],
};

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS onboarding_state (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           completed INTEGER NOT NULL DEFAULT 0 CHECK (completed IN (0, 1))
         ) STRICT;",
    )
}

impl SettingsStore {
    pub fn onboarding_completed(&self) -> AppResult<bool> {
        let stored = ROW.read(&self.lock(), |row| row.get(0))?;
        Ok(stored.unwrap_or(false))
    }

    pub fn set_onboarding_completed(&self, completed: bool) -> AppResult<bool> {
        ROW.save(&self.lock(), [completed])?;
        Ok(completed)
    }
}
