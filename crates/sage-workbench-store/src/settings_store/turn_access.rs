use rusqlite::{Connection, OptionalExtension, params};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::SettingsStore;
use super::chat_access::{mode_text, read_mode};

const MAX_TURN_ACCESS: i64 = 4096;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS turn_access (
               client_intent_id TEXT PRIMARY KEY CHECK (length(client_intent_id) BETWEEN 1 AND 256),
               mode TEXT NOT NULL
             ) STRICT;",
        )
        .db()
}

impl SettingsStore {
    pub fn record_turn_access(
        &self,
        client_intent_id: &str,
        mode: SessionAccessMode,
    ) -> AppResult<()> {
        let connection = self.lock();
        connection
            .execute(
                "INSERT OR REPLACE INTO turn_access(client_intent_id,mode) VALUES (?1,?2)",
                params![client_intent_id, mode_text(mode)],
            )
            .db()?;
        connection
            .execute(
                "DELETE FROM turn_access WHERE rowid <=
                   (SELECT MAX(rowid) FROM turn_access) - ?1",
                [MAX_TURN_ACCESS],
            )
            .db()?;
        Ok(())
    }

    pub fn turn_access(&self, client_intent_id: &str) -> AppResult<Option<SessionAccessMode>> {
        let text: Option<String> = self
            .lock()
            .query_row(
                "SELECT mode FROM turn_access WHERE client_intent_id=?1",
                [client_intent_id],
                |row| row.get(0),
            )
            .optional()
            .db()?;
        Ok(text
            .map(|text| read_mode(client_intent_id, &text).unwrap_or(SessionAccessMode::ReadOnly)))
    }
}
