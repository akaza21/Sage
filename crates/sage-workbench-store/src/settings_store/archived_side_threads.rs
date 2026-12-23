use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::SettingsStore;
use crate::chat_rows::MAX_ARCHIVED_CHATS;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS archived_side_threads (
           sequence INTEGER PRIMARY KEY,
           chat_id TEXT NOT NULL UNIQUE,
           main_chat_id TEXT NOT NULL
         ) STRICT;",
        )
        .db()
}

impl SettingsStore {
    pub fn remember_archived_side_thread(
        &self,
        chat_id: &str,
        main_chat_id: &str,
    ) -> AppResult<()> {
        let mut connection = self.lock();
        let transaction = connection.transaction().db()?;
        transaction
            .execute(
                "INSERT OR REPLACE INTO archived_side_threads(chat_id,main_chat_id) VALUES (?1,?2)",
                params![chat_id, main_chat_id],
            )
            .db()?;
        transaction
            .execute(
                "DELETE FROM archived_side_threads WHERE sequence NOT IN (
                   SELECT sequence FROM archived_side_threads ORDER BY sequence DESC LIMIT ?1)",
                [MAX_ARCHIVED_CHATS as i64],
            )
            .db()?;
        transaction.commit().db()
    }

    pub fn take_archived_side_thread(&self, chat_id: &str) -> AppResult<Option<String>> {
        self.lock()
            .query_row(
                "DELETE FROM archived_side_threads WHERE chat_id=?1 RETURNING main_chat_id",
                [chat_id],
                |row| row.get(0),
            )
            .optional()
            .db()
    }
}
