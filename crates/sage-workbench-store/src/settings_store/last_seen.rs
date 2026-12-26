use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::query::Query;

use super::SettingsStore;
use super::single_row::SingleRow;

const ROW: SingleRow = SingleRow {
    table: "last_seen",
    columns: &["at"],
};

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS last_seen (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           at INTEGER NOT NULL CHECK (at >= 0)
         ) STRICT;",
    )
}

impl SettingsStore {
    pub fn last_seen(&self) -> AppResult<Option<i64>> {
        ROW.read(&self.lock(), |row| row.get(0))
    }

    pub fn set_last_seen(&self, at: i64) -> AppResult<()> {
        ROW.save(&self.lock(), [at])
    }
}
