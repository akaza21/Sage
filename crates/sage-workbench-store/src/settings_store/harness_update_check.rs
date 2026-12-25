use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::query::Query;

use super::SettingsStore;
use super::single_row::SingleRow;

const ROW: SingleRow = SingleRow {
    table: "harness_update_check",
    columns: &["enabled"],
};

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS harness_update_check (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           enabled INTEGER NOT NULL CHECK (enabled IN (0, 1))
         ) STRICT;",
    )
}

impl SettingsStore {
    pub fn harness_update_check(&self) -> AppResult<bool> {
        ROW.choice(&self.lock())
    }

    pub fn set_harness_update_check(&self, enabled: bool) -> AppResult<bool> {
        ROW.save(&self.lock(), [enabled])?;
        Ok(enabled)
    }
}
