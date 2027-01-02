use std::collections::HashMap;

use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_core::sync::lock;
use sage_db::error::SqliteResultExt;
use sage_db::query::Query;

use super::SettingsStore;

const SMALL_BYTES: i64 = 1024 * 1024;
const MAX_TOTAL_BYTES: i64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsentWorkRow {
    pub chat_id: String,
    pub part: String,
    pub body: Option<String>,
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS unsent_work (
               chat_id TEXT NOT NULL,
               part TEXT NOT NULL,
               body TEXT NOT NULL,
               PRIMARY KEY (chat_id, part)
             ) STRICT;",
    )
}

impl SettingsStore {
    fn with_unsent_connection<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> AppResult<T>,
    ) -> AppResult<T> {
        let mut guard = lock(&self.1);
        if let Some(connection) = guard.as_mut() {
            return f(connection);
        }
        drop(guard);
        let mut fallback = self.lock();
        f(&mut fallback)
    }

    /// Coalesces duplicate updates within `rows` and skips committing when all
    /// requested `(chat_id, part, body)` values already match persisted state
    /// so quit flushes produce zero duplicate writes of unchanged drafts (#1443).
    pub fn save_unsent_work(
        &self,
        rows: impl IntoIterator<Item = UnsentWorkRow>,
    ) -> AppResult<Vec<(String, String)>> {
        let mut coalesced: HashMap<(String, String), Option<String>> = HashMap::new();
        let mut order: Vec<(String, String)> = Vec::new();
        for UnsentWorkRow {
            chat_id,
            part,
            body,
        } in rows
        {
            let key = (chat_id, part);
            if !coalesced.contains_key(&key) {
                order.push(key.clone());
            }
            coalesced.insert(key, body);
        }
        if order.is_empty() {
            return Ok(Vec::new());
        }

        let mut wrote = false;
        let too_large = self.with_unsent_connection(|connection| {
            let mut deltas: Vec<(String, String, Option<String>)> = Vec::new();
            for key in order {
                let desired = coalesced.remove(&key).unwrap_or(None);
                let existing: Option<String> = connection.maybe(
                    "SELECT body FROM unsent_work WHERE chat_id=?1 AND part=?2",
                    params![key.0, key.1],
                    |row| row.get(0),
                )?;
                if existing != desired {
                    deltas.push((key.0, key.1, desired));
                }
            }
            if deltas.is_empty() {
                return Ok(Vec::new());
            }
            let transaction = connection.transaction().db()?;
            let mut too_large = Vec::new();
            for (chat_id, part, body) in deltas {
                transaction.run(
                    "DELETE FROM unsent_work WHERE chat_id=?1 AND part=?2",
                    params![chat_id, part],
                )?;
                let Some(body) = body else {
                    continue;
                };
                let kept = transaction.run(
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
                )?;
                if kept == 0 {
                    too_large.push((chat_id, part));
                }
            }
            transaction.commit().db()?;
            wrote = true;
            Ok(too_large)
        })?;
        if wrote {
            self.record_write();
        }
        Ok(too_large)
    }

    pub fn unsent_work(&self) -> AppResult<Vec<UnsentWorkRow>> {
        self.with_unsent_connection(|connection| {
            connection.rows(
                "SELECT chat_id, part, body FROM unsent_work ORDER BY rowid",
                [],
                |row| {
                    Ok(UnsentWorkRow {
                        chat_id: row.get(0)?,
                        part: row.get(1)?,
                        body: row.get(2)?,
                    })
                },
            )
        })
    }
}
