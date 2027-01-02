use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::query::Query;

use super::SettingsStore;
use super::single_row::SingleRow;

const ROW: SingleRow = SingleRow {
    table: "tray_preferences",
    columns: &["keep_in_tray"],
};

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS tray_preferences (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           keep_in_tray INTEGER NOT NULL CHECK (keep_in_tray IN (0, 1))
         ) STRICT;",
    )
}

impl SettingsStore {
    pub fn keep_in_tray(&self) -> AppResult<bool> {
        Ok(ROW.read(&self.lock(), |row| row.get(0))?.unwrap_or(false))
    }

    pub fn set_keep_in_tray(&self, enabled: bool) -> AppResult<bool> {
        ROW.save(&self.lock(), [enabled])?;
        Ok(enabled)
    }
}
