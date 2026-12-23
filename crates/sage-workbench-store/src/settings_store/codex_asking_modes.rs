use rusqlite::OptionalExtension;
use sage_acp_core::CODEX_ASKING_MODES;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::error::{AppError, AppResult};
use sage_db::{database::Database, error::SqliteResultExt};

use super::SettingsStore;

const CODEX: &str = "codex-app-server";

impl SettingsStore {
    pub fn keep_saved_codex_chats_read_only(&self, database: &Database, now: i64) -> AppResult<()> {
        let (sessions, drafts) = {
            let connection = self.lock();
            let settled: bool = connection
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='codex_asking_modes_settled')",
                    [],
                    |row| row.get(0),
                )
                .db()?;
            if settled {
                return Ok(());
            }
            let ids = |sql: &str| -> AppResult<Vec<String>> {
                let mut statement = connection.prepare(sql).db()?;
                let rows = statement.query_map([], |row| row.get(0)).db()?;
                rows.collect::<Result<_, _>>().db()
            };
            (
                ids("SELECT session_id FROM chat_access_choices")?,
                ids("SELECT chat_id FROM chat_draft_access_choices")?,
            )
        };
        let asks = |mode: SessionAccessMode| CODEX_ASKING_MODES.contains(&mode);
        for chat in drafts {
            if let Some(draft) = self.chat_draft_access(&chat)?
                && draft.binding_id == CODEX
                && asks(draft.mode)
            {
                self.set_chat_draft_access(&chat, CODEX, SessionAccessMode::ReadOnly, now)?;
            }
        }
        for session in sessions {
            let owner: Option<(String, String)> = database
                .connection()
                .query_row(
                    "SELECT project_id, chat_id FROM agent_sessions WHERE id=?1",
                    [&session],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .db()?;
            let Some((project, chat)) = owner else {
                continue;
            };
            let current = sage_acp_store::current_or_last_session(database, &project, &chat)
                .map_err(|error| AppError::InvalidRequest(error.to_string()))?;
            if let Some(current) = current
                && current.binding_id == CODEX
                && self
                    .newest_chat_access(&chat, &current.chat_session_ids)?
                    .is_some_and(asks)
            {
                self.set_chat_access(&current.session_id, SessionAccessMode::ReadOnly, now)?;
            }
        }
        self.lock()
            .execute_batch(
                "BEGIN;
                 DELETE FROM binding_access_modes
                   WHERE binding_id='codex-app-server' AND mode IN ('ask','acceptEdits','auto');
                 CREATE TABLE codex_asking_modes_settled (singleton INTEGER) STRICT;
                 COMMIT;",
            )
            .db()
    }
}
