use std::collections::HashMap;

use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::SettingsStore;
use crate::chat::archive::ArchivedThreadChat;

const MAX_REMEMBERED_CHATS: i64 = 2048;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS archived_thread_chats (
           sequence INTEGER PRIMARY KEY,
           chat_id TEXT NOT NULL UNIQUE,
           thread_id TEXT NOT NULL,
           main_chat_id TEXT
         ) STRICT;",
        )
        .db()
}

impl SettingsStore {
    pub fn remember_archived_thread(
        &self,
        thread_id: &str,
        chats: &[ArchivedThreadChat],
    ) -> AppResult<()> {
        let mut connection = self.lock();
        let transaction = connection.transaction().db()?;
        for chat in chats {
            transaction
                .execute(
                    "INSERT OR REPLACE INTO archived_thread_chats(chat_id,thread_id,main_chat_id)
                     VALUES (?1,?2,?3)",
                    params![chat.chat_id, thread_id, chat.main_chat_id],
                )
                .db()?;
        }
        transaction
            .execute(
                "DELETE FROM archived_thread_chats WHERE sequence <= (
                   SELECT MAX(sequence) FROM archived_thread_chats) - ?1",
                [MAX_REMEMBERED_CHATS],
            )
            .db()?;
        transaction.commit().db()
    }

    pub fn archived_thread(&self, thread_id: &str) -> AppResult<Vec<ArchivedThreadChat>> {
        self.lock()
            .prepare(
                "SELECT chat_id,main_chat_id FROM archived_thread_chats
                 WHERE thread_id=?1 ORDER BY sequence",
            )
            .db()?
            .query_map([thread_id], |row| {
                Ok(ArchivedThreadChat {
                    chat_id: row.get(0)?,
                    main_chat_id: row.get(1)?,
                })
            })
            .db()?
            .collect::<Result<_, _>>()
            .db()
    }

    pub fn threads_of_archived_chats(&self) -> AppResult<HashMap<String, String>> {
        self.lock()
            .prepare("SELECT chat_id,thread_id FROM archived_thread_chats WHERE chat_id<>thread_id")
            .db()?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .db()?
            .collect::<Result<_, _>>()
            .db()
    }

    pub fn forget_archived_thread(&self, thread_id: &str) -> AppResult<()> {
        self.lock()
            .execute(
                "DELETE FROM archived_thread_chats WHERE thread_id=?1",
                [thread_id],
            )
            .db()?;
        Ok(())
    }
}
