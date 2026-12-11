use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;
use crate::chat_rows::validate_chat_identifier;

pub(crate) const MAX_CHAT_READ_MARKS: usize = crate::project_registry::MAX_RAIL_CHATS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatReadMark {
    pub chat_id: String,

    pub read_through: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatReadMarkWrite {
    #[serde(flatten)]
    pub mark: ChatReadMark,
    pub evicted: Vec<String>,

    pub sequence: i64,
    pub capacity: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatReadMarks {
    pub marks: Vec<ChatReadMark>,
    pub capacity: usize,
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS chat_read_marks (
           chat_id TEXT PRIMARY KEY,
           read_through INTEGER NOT NULL CHECK (read_through >= 0),
           -- Read order: the most recently read marks are kept.
           sequence INTEGER NOT NULL
         ) STRICT;",
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn chat_read_marks(&self) -> AppResult<ChatReadMarks> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut statement = connection
            .prepare(
                "SELECT chat_id, read_through FROM chat_read_marks
             ORDER BY sequence DESC LIMIT ?1",
            )
            .db()?;
        let marks = statement
            .query_map([MAX_CHAT_READ_MARKS as i64], |row| {
                Ok(ChatReadMark {
                    chat_id: row.get(0)?,
                    read_through: row.get(1)?,
                })
            })
            .db()?
            .collect::<Result<Vec<_>, _>>()
            .db()?;
        Ok(ChatReadMarks {
            marks,
            capacity: MAX_CHAT_READ_MARKS,
        })
    }

    pub fn mark_chat_read(
        &self,
        mark: &ChatReadMark,
        retained: &[String],
    ) -> AppResult<ChatReadMarkWrite> {
        validate_chat_identifier("Chat ID", &mark.chat_id)?;
        if mark.read_through < 0 {
            return Err(sage_core::error::AppError::InvalidRequest(
                "chat read time is negative".into(),
            ));
        }
        let mut connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transaction = connection.transaction().db()?;
        transaction
            .execute(
                "INSERT INTO chat_read_marks(chat_id, read_through, sequence)
             VALUES (?1, ?2, (SELECT COALESCE(MAX(sequence), 0) + 1 FROM chat_read_marks))
             ON CONFLICT(chat_id) DO UPDATE SET
               read_through = MAX(read_through, excluded.read_through),
               sequence = excluded.sequence",
                params![mark.chat_id, mark.read_through],
            )
            .db()?;
        let evicted = transaction
            .prepare(
                "DELETE FROM chat_read_marks WHERE chat_id IN (
                   SELECT chat_id FROM chat_read_marks
                   WHERE chat_id <> ?2
                   ORDER BY chat_id IN (SELECT value FROM json_each(?3)), sequence
                   LIMIT MAX(0, (SELECT COUNT(*) FROM chat_read_marks) - ?1)
                 )
                 RETURNING chat_id",
            )
            .db()?
            .query_map(
                params![
                    MAX_CHAT_READ_MARKS as i64,
                    mark.chat_id,
                    serde_json::Value::from(retained).to_string()
                ],
                |row| row.get(0),
            )
            .db()?
            .collect::<Result<Vec<String>, _>>()
            .db()?;
        let (read_through, sequence) = transaction
            .query_row(
                "SELECT read_through, sequence FROM chat_read_marks WHERE chat_id = ?1",
                [&mark.chat_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .db()?;
        transaction.commit().db()?;
        Ok(ChatReadMarkWrite {
            mark: ChatReadMark {
                chat_id: mark.chat_id.clone(),
                read_through,
            },
            evicted,
            sequence,
            capacity: MAX_CHAT_READ_MARKS,
        })
    }

    pub fn chat_read_mark_ids(&self) -> AppResult<Vec<String>> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let chats = connection
            .prepare("SELECT chat_id FROM chat_read_marks")
            .db()?
            .query_map([], |row| row.get::<_, String>(0))
            .db()?
            .collect::<Result<Vec<_>, _>>()
            .db()?;
        Ok(chats)
    }

    pub fn forget_chat_read_marks(&self, chat_ids: &[String]) -> AppResult<usize> {
        let mut connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transaction = connection.transaction().db()?;
        let mut forgotten = 0;
        for chat in chat_ids {
            forgotten += transaction
                .execute("DELETE FROM chat_read_marks WHERE chat_id = ?1", [chat])
                .db()?;
        }
        transaction.commit().db()?;
        Ok(forgotten)
    }

    pub fn mark_chat_unread(&self, chat_id: &str) -> AppResult<()> {
        validate_chat_identifier("Chat ID", chat_id)?;
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .execute("DELETE FROM chat_read_marks WHERE chat_id = ?1", [chat_id])
            .db()?;
        Ok(())
    }
}
