use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::query::Query;

use super::SettingsStore;
use crate::chat::archive::ArchivedThreadChat;

pub const MAX_REMEMBERED_ARCHIVED_CHATS: usize =
    sage_core::limits::LIMITS.durable.chats_global as usize;
const MAX_REMEMBERED_CHATS: i64 = MAX_REMEMBERED_ARCHIVED_CHATS as i64;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS archived_thread_chats (
           sequence INTEGER PRIMARY KEY,
           chat_id TEXT NOT NULL UNIQUE,
           thread_id TEXT NOT NULL,
           main_chat_id TEXT
         ) STRICT;
         CREATE INDEX IF NOT EXISTS idx_archived_thread_chats_thread
           ON archived_thread_chats(thread_id);",
    )
}

impl SettingsStore {
    pub fn remember_archived_thread(
        &self,
        thread_id: &str,
        chats: &[ArchivedThreadChat],
    ) -> AppResult<()> {
        self.change(|transaction| {
            for chat in chats {
                transaction.run(
                    "INSERT OR REPLACE INTO archived_thread_chats(chat_id,thread_id,main_chat_id)
                     VALUES (?1,?2,?3)",
                    params![chat.chat_id, thread_id, chat.main_chat_id],
                )?;
            }
            transaction.run(
                "DELETE FROM archived_thread_chats
                 WHERE sequence NOT IN (
                   SELECT sequence FROM archived_thread_chats
                   ORDER BY sequence DESC LIMIT ?1
                 )",
                [MAX_REMEMBERED_CHATS],
            )?;
            Ok(())
        })
    }

    pub fn archived_thread(&self, thread_id: &str) -> AppResult<Vec<ArchivedThreadChat>> {
        self.read_connection().rows(
            "SELECT chat_id,main_chat_id FROM archived_thread_chats
                 WHERE thread_id=?1 ORDER BY sequence",
            [thread_id],
            |row| {
                Ok(ArchivedThreadChat {
                    chat_id: row.get(0)?,
                    main_chat_id: row.get(1)?,
                })
            },
        )
    }

    pub fn threads_of_archived_chats(&self) -> AppResult<HashMap<String, String>> {
        self.read_connection()
            .rows(
                "SELECT chat_id,thread_id FROM archived_thread_chats WHERE chat_id<>thread_id",
                [],
                |row| <(String, String)>::try_from(row),
            )
            .map(HashMap::from_iter)
    }

    /// Resolves `chat_id -> parent thread_id` for a bounded page of chat IDs
    /// without scanning the full `archived_thread_chats` table (#1426).
    pub fn archived_thread_parents_for(
        &self,
        chat_ids: &[&str],
    ) -> AppResult<HashMap<String, String>> {
        if chat_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let ids_json = serde_json::json!(chat_ids).to_string();
        self.read_connection()
            .rows(
                "SELECT chat_id, thread_id FROM archived_thread_chats
                 WHERE chat_id <> thread_id
                   AND chat_id IN (SELECT value FROM json_each(?1))",
                [ids_json],
                |row| <(String, String)>::try_from(row),
            )
            .map(HashMap::from_iter)
    }

    /// Counts non-root archived member chats per `thread_id` for a bounded page
    /// of archived root IDs (#1426).
    pub fn archived_thread_child_counts(
        &self,
        thread_ids: &[&str],
    ) -> AppResult<HashMap<String, usize>> {
        if thread_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let ids_json = serde_json::json!(thread_ids).to_string();
        self.read_connection()
            .rows(
                "SELECT thread_id, COUNT(*) FROM archived_thread_chats
                 WHERE chat_id <> thread_id
                   AND thread_id IN (SELECT value FROM json_each(?1))
                 GROUP BY thread_id",
                [ids_json],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        usize::try_from(row.get::<_, i64>(1)?.max(0)).unwrap_or(0),
                    ))
                },
            )
            .map(HashMap::from_iter)
    }

    pub fn forget_archived_thread(&self, thread_id: &str) -> AppResult<()> {
        let deleted = self.change(|transaction| {
            transaction.run(
                "DELETE FROM archived_thread_chats WHERE thread_id=?1",
                [thread_id],
            )
        })?;
        let _ = deleted;
        Ok(())
    }

    /// Removes archived-thread metadata for any permanently deleted chats (#1431).
    pub fn forget_archived_chats(&self, chat_ids: &[&str]) -> AppResult<usize> {
        if chat_ids.is_empty() {
            return Ok(0);
        }
        let ids_json = serde_json::json!(chat_ids).to_string();
        self.change(|transaction| {
            transaction.run(
                "DELETE FROM archived_thread_chats
                 WHERE chat_id IN (SELECT value FROM json_each(?1))
                    OR thread_id IN (SELECT value FROM json_each(?1))",
                [ids_json],
            )
        })
    }

    /// Removes orphaned `archived_thread_chats` rows whose `chat_id` no longer
    /// exists in `sage.db` (#1431 crash recovery).
    pub(crate) fn retain_archived_threads_for_live_chats(
        &self,
        live_chat_ids: &HashSet<String>,
    ) -> AppResult<usize> {
        let stored: Vec<String> = self
            .read_connection()
            .values("SELECT chat_id FROM archived_thread_chats", [])?;
        let stale: Vec<String> = stored
            .into_iter()
            .filter(|id| !live_chat_ids.contains(id))
            .collect();
        if stale.is_empty() {
            return Ok(0);
        }
        let borrowed: Vec<&str> = stale.iter().map(String::as_str).collect();
        self.forget_archived_chats(&borrowed)
    }
}
