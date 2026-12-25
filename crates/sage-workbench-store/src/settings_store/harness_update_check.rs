use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::{SettingsStore, save_choice, saved_choice};

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS harness_update_check (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           enabled INTEGER NOT NULL CHECK (enabled IN (0, 1))
         ) STRICT;",
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn harness_update_check(&self) -> AppResult<bool> {
        saved_choice(&self.lock(), "harness_update_check", "enabled")
    }

    pub fn set_harness_update_check(&self, enabled: bool) -> AppResult<bool> {
        save_choice(&self.lock(), "harness_update_check", "enabled", enabled)?;
        Ok(enabled)
    }
}
