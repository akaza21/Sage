use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::SettingsStore;

const SMALL_BYTES: i64 = 1024 * 1024;
const MAX_TOTAL_BYTES: i64 = 64 * 1024 * 1024;

pub struct UnsentWorkRow {
    pub chat_id: String,
    pub part: String,
    pub body: Option<String>,
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS unsent_work (
               chat_id TEXT NOT NULL,
               part TEXT NOT NULL,
               body TEXT NOT NULL,
               PRIMARY KEY (chat_id, part)
             ) STRICT;",
        )
        .db()
}

impl SettingsStore {
    pub fn save_unsent_work(
        &self,
        rows: impl IntoIterator<Item = UnsentWorkRow>,
    ) -> AppResult<Vec<(String, String)>> {
        let mut connection = self
            .1
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transaction = connection.transaction().db()?;
        let mut too_large = Vec::new();
        for UnsentWorkRow {
            chat_id,
            part,
            body,
        } in rows
        {
            transaction
                .execute(
                    "DELETE FROM unsent_work WHERE chat_id=?1 AND part=?2",
                    params![chat_id, part],
                )
                .db()?;
            let Some(body) = body else {
                continue;
            };
            let kept = transaction
                .execute(
                    "INSERT INTO unsent_work(chat_id, part, body) SELECT ?1, ?2, ?3
                     WHERE ?4<=?5 OR ?4+(SELECT COALESCE(SUM(octet_length(body)),0)
                                         FROM unsent_work)<=?6",
                    params![
                        chat_id,
                        part,
                        body,
                        body.len() as i64,
                        SMALL_BYTES,
                        MAX_TOTAL_BYTES
                    ],
                )
                .db()?;
            if kept == 0 {
                too_large.push((chat_id, part));
            }
        }
        transaction.commit().db()?;
        Ok(too_large)
    }

    pub fn unsent_work(&self) -> AppResult<Vec<UnsentWorkRow>> {
        let connection = self
            .1
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut statement = connection
            .prepare("SELECT chat_id, part, body FROM unsent_work ORDER BY rowid")
            .db()?;
        let rows = statement
            .query_map([], |row| {
                Ok(UnsentWorkRow {
                    chat_id: row.get(0)?,
                    part: row.get(1)?,
                    body: row.get(2)?,
                })
            })
            .db()?;
        rows.collect::<Result<_, _>>().db()
    }
}
