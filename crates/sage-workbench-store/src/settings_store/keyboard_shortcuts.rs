use std::collections::BTreeMap;

use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;
use sage_db::query::Query;

use super::SettingsStore;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS keyboard_shortcuts (
           command_id TEXT PRIMARY KEY CHECK (length(command_id) BETWEEN 1 AND 128),
           keys TEXT NOT NULL CHECK (length(keys) <= 256)
         ) STRICT;",
    )
}

impl SettingsStore {
    pub fn keyboard_shortcuts(&self) -> AppResult<BTreeMap<String, String>> {
        self.read_connection()
            .rows(
                "SELECT command_id, keys FROM keyboard_shortcuts",
                [],
                |row| <(String, String)>::try_from(row),
            )
            .map(BTreeMap::from_iter)
    }

    pub fn set_keyboard_shortcuts(&self, shortcuts: &BTreeMap<String, String>) -> AppResult<()> {
        let mut connection = self.lock();
        let transaction = connection.transaction().db()?;
        transaction.run("DELETE FROM keyboard_shortcuts", [])?;
        for (command_id, keys) in shortcuts {
            transaction.run(
                "INSERT INTO keyboard_shortcuts(command_id, keys) VALUES (?1, ?2)",
                [command_id, keys],
            )?;
        }
        transaction.commit().db()
    }
}
