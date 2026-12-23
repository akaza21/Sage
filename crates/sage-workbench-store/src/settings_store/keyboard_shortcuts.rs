use std::collections::BTreeMap;

use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::SettingsStore;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS keyboard_shortcuts (
           command_id TEXT PRIMARY KEY CHECK (length(command_id) BETWEEN 1 AND 128),
           keys TEXT NOT NULL CHECK (length(keys) <= 256)
         ) STRICT;",
        )
        .db()
}

impl SettingsStore {
    /// The keys a person chose, by command. Several keys are separated by spaces, and a command
    /// without keys has an empty text.
    pub fn keyboard_shortcuts(&self) -> AppResult<BTreeMap<String, String>> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut statement = connection
            .prepare("SELECT command_id, keys FROM keyboard_shortcuts")
            .db()?;
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .db()?;
        rows.collect::<Result<_, _>>().db()
    }

    pub fn set_keyboard_shortcuts(&self, shortcuts: &BTreeMap<String, String>) -> AppResult<()> {
        let mut connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transaction = connection.transaction().db()?;
        transaction
            .execute("DELETE FROM keyboard_shortcuts", [])
            .db()?;
        for (command_id, keys) in shortcuts {
            transaction
                .execute(
                    "INSERT INTO keyboard_shortcuts(command_id, keys) VALUES (?1, ?2)",
                    [command_id, keys],
                )
                .db()?;
        }
        transaction.commit().db()
    }
}
