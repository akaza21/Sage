use std::collections::HashMap;

use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::SettingsStore;

pub const MAX_COMPOSER_DRAFTS: usize = 64;
const MAX_DRAFT_BYTES: usize = 1024 * 1024;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS composer_drafts (
           chat_key TEXT PRIMARY KEY,
           text TEXT NOT NULL
         ) STRICT;",
        )
        .db()
}

impl SettingsStore {
    pub fn composer_drafts(&self) -> AppResult<HashMap<String, String>> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .prepare("SELECT chat_key, text FROM composer_drafts")
            .db()?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .db()?
            .collect::<Result<_, _>>()
            .db()
    }

    pub fn set_composer_drafts(&self, drafts: &HashMap<String, String>) -> AppResult<()> {
        let mut connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transaction = connection.transaction().db()?;
        transaction
            .execute("DELETE FROM composer_drafts", [])
            .db()?;
        for (chat_key, text) in drafts
            .iter()
            .filter(|(_, text)| text.len() <= MAX_DRAFT_BYTES)
            .take(MAX_COMPOSER_DRAFTS)
        {
            transaction
                .execute(
                    "INSERT INTO composer_drafts(chat_key, text) VALUES (?1, ?2)",
                    [chat_key, text],
                )
                .db()?;
        }
        transaction.commit().db()
    }
}
