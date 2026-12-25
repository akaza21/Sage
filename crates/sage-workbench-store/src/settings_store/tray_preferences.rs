use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::{SettingsStore, save_choice, saved_choice};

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
        saved_choice(&self.lock(), "tray_preferences", "keep_in_tray")
    }

    pub fn set_keep_in_tray(&self, enabled: bool) -> AppResult<bool> {
        save_choice(&self.lock(), "tray_preferences", "keep_in_tray", enabled)?;
        Ok(enabled)
    }
}
