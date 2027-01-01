use std::sync::atomic::Ordering;

use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::query::Query;
use serde::{Deserialize, Serialize};

use super::SettingsStore;
use crate::chat_rows::validate_chat_identifier;

pub(crate) const MAX_CHAT_READ_MARKS: usize = {
    let global = sage_core::limits::LIMITS.durable.chats_global as usize;
    let rail = crate::project_registry::MAX_RAIL_CHATS;
    if global > rail { global } else { rail }
};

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
    connection.script(
        "CREATE TABLE IF NOT EXISTS chat_read_marks (
           chat_id TEXT PRIMARY KEY,
           read_through INTEGER NOT NULL CHECK (read_through >= 0),
           -- Read order: the most recently read marks are kept.
           sequence INTEGER NOT NULL
         ) STRICT;",
    )
}

impl SettingsStore {
    pub fn chat_read_marks_generation(&self) -> u64 {
        self.2.chat_read_marks_generation.load(Ordering::Acquire)
    }

    pub fn chat_read_marks(&self) -> AppResult<ChatReadMarks> {
        let connection = self.read_connection();
        let marks = connection.rows(
            "SELECT chat_id, read_through FROM chat_read_marks
             ORDER BY sequence DESC LIMIT ?1",
            [MAX_CHAT_READ_MARKS as i64],
            |row| {
                Ok(ChatReadMark {
                    chat_id: row.get(0)?,
                    read_through: row.get(1)?,
                })
            },
        )?;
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
        // Coalesce repeated writes of the exact same most-recent read mark (#1443).
        {
            let reader = self.read_connection();
            let current: Option<(i64, i64, i64, i64)> = reader.maybe(
                "SELECT m.read_through, m.sequence,
                        (SELECT COALESCE(MAX(sequence), 0) FROM chat_read_marks),
                        (SELECT COUNT(*) FROM chat_read_marks)
                 FROM chat_read_marks m WHERE m.chat_id = ?1",
                [&mark.chat_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )?;
            if let Some((read_through, sequence, max_seq, total)) = current
                && read_through >= mark.read_through
                && sequence == max_seq
                && total <= MAX_CHAT_READ_MARKS as i64
            {
                return Ok(ChatReadMarkWrite {
                    mark: ChatReadMark {
                        chat_id: mark.chat_id.clone(),
                        read_through,
                    },
                    evicted: Vec::new(),
                    sequence,
                    capacity: MAX_CHAT_READ_MARKS,
                });
            }
        }
        let retained_json = serde_json::Value::from(retained).to_string();
        let written =
            self.change(|transaction| upsert_read_mark_in(transaction, mark, &retained_json))?;
        self.2
            .chat_read_marks_generation
            .fetch_add(1, Ordering::AcqRel);
        Ok(written)
    }

    /// Coalesces a batch of chat read marks into a single SQLite transaction (#1443).
    pub fn mark_chats_read_batch(
        &self,
        marks: &[ChatReadMark],
        retained: &[String],
    ) -> AppResult<Vec<ChatReadMarkWrite>> {
        if marks.is_empty() {
            return Ok(Vec::new());
        }
        for mark in marks {
            validate_chat_identifier("Chat ID", &mark.chat_id)?;
            if mark.read_through < 0 {
                return Err(sage_core::error::AppError::InvalidRequest(
                    "chat read time is negative".into(),
                ));
            }
        }
        let retained_json = serde_json::Value::from(retained).to_string();
        let results = self.change(|transaction| {
            let mut out = Vec::with_capacity(marks.len());
            for mark in marks {
                out.push(upsert_read_mark_in(transaction, mark, &retained_json)?);
            }
            Ok(out)
        })?;
        self.2
            .chat_read_marks_generation
            .fetch_add(1, Ordering::AcqRel);
        Ok(results)
    }

    pub fn mark_chat_unread(&self, chat_id: &str) -> AppResult<()> {
        validate_chat_identifier("Chat ID", chat_id)?;
        let deleted = {
            let connection = self.lock();
            connection.run("DELETE FROM chat_read_marks WHERE chat_id = ?1", [chat_id])?
        };
        if deleted > 0 {
            self.record_write();
            self.2
                .chat_read_marks_generation
                .fetch_add(1, Ordering::AcqRel);
        }
        Ok(())
    }
}

fn upsert_read_mark_in(
    transaction: &rusqlite::Transaction<'_>,
    mark: &ChatReadMark,
    retained_json: &str,
) -> AppResult<ChatReadMarkWrite> {
    transaction.run(
        "INSERT INTO chat_read_marks(chat_id, read_through, sequence)
         VALUES (?1, ?2, (SELECT COALESCE(MAX(sequence), 0) + 1 FROM chat_read_marks))
         ON CONFLICT(chat_id) DO UPDATE SET
           read_through = MAX(read_through, excluded.read_through),
           sequence = excluded.sequence",
        params![mark.chat_id, mark.read_through],
    )?;
    let evicted = transaction.values(
        "DELETE FROM chat_read_marks WHERE chat_id IN (
           SELECT chat_id FROM chat_read_marks
           WHERE chat_id <> ?2
           ORDER BY chat_id IN (SELECT value FROM json_each(?3)), sequence
           LIMIT MAX(0, (SELECT COUNT(*) FROM chat_read_marks) - ?1)
         )
         RETURNING chat_id",
        params![MAX_CHAT_READ_MARKS as i64, mark.chat_id, retained_json],
    )?;
    let (read_through, sequence) = transaction.one(
        "SELECT read_through, sequence FROM chat_read_marks WHERE chat_id = ?1",
        [&mark.chat_id],
        |row| row.try_into(),
    )?;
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
