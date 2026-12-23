use std::collections::HashMap;

use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::SettingsStore;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS unsent_text (
               chat_id TEXT PRIMARY KEY,
               text TEXT NOT NULL
             ) STRICT;",
        )
        .db()
}

impl SettingsStore {
    pub fn save_unsent_text<'a>(
        &self,
        texts: impl IntoIterator<Item = (&'a String, &'a String)>,
    ) -> AppResult<()> {
        let mut connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transaction = connection.transaction().db()?;
        for (chat_id, text) in texts {
            transaction
                .execute(
                    "INSERT OR REPLACE INTO unsent_text(chat_id, text) VALUES (?1, ?2)",
                    params![chat_id, text],
                )
                .db()?;
        }
        transaction.commit().db()
    }

    pub fn take_unsent_text(&self) -> AppResult<HashMap<String, String>> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut statement = connection
            .prepare("DELETE FROM unsent_text RETURNING chat_id, text")
            .db()?;
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .db()?;
        rows.collect::<Result<_, _>>().db()
    }
}
