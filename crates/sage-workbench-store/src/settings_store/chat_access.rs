use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;

use super::SettingsStore;
use sage_acp_protocol::access_mode::SessionAccessMode;

pub(super) const MAX_CHAT_ACCESS_CHOICES: usize = 256;

pub const ACCESS_CONFIRMATION_MILLIS: i64 = 120_000;

const MAX_PENDING_CONFIRMATIONS: usize = 8;
const MAX_SESSION_ID_BYTES: usize = 256;
const MODES: &str = "'readOnly','ask','workspaceWrite','acceptEdits','plan','auto','fullAccess'";

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS chat_access_confirmations (
           session_id TEXT PRIMARY KEY CHECK (length(session_id) BETWEEN 1 AND 256),
           mode TEXT NOT NULL CHECK (mode IN ({MODES})),
           token TEXT NOT NULL CHECK (length(token) = 36),
           expires_at INTEGER NOT NULL
         ) STRICT;
         CREATE TABLE IF NOT EXISTS chat_access_choices (
           session_id TEXT PRIMARY KEY CHECK (length(session_id) BETWEEN 1 AND 256),
           mode TEXT NOT NULL,
           chosen_at INTEGER NOT NULL,
           sequence INTEGER NOT NULL
         ) STRICT;
         CREATE TABLE IF NOT EXISTS chat_draft_access_choices (
           chat_id TEXT PRIMARY KEY CHECK (length(chat_id) BETWEEN 1 AND 256),
           binding_id TEXT NOT NULL CHECK (length(binding_id) BETWEEN 1 AND 256),
           mode TEXT NOT NULL CHECK (mode IN ({MODES})),
           chosen_at INTEGER NOT NULL,
           sequence INTEGER NOT NULL
         ) STRICT;"
        ))
        .db()?;
    Ok(())
}

pub(super) fn validate_session(session_id: &str) -> AppResult<()> {
    if session_id.is_empty() || session_id.len() > MAX_SESSION_ID_BYTES {
        return Err(AppError::InvalidRequest("Session ID is invalid.".into()));
    }
    Ok(())
}

pub(super) fn mode_text(mode: SessionAccessMode) -> String {
    match serde_json::to_value(mode) {
        Ok(serde_json::Value::String(text)) => text,
        _ => unreachable!("access modes serialize as strings"),
    }
}

pub(super) fn read_mode(session_id: &str, text: &str) -> Option<SessionAccessMode> {
    let mode = serde_json::from_value(serde_json::Value::String(text.to_owned())).ok();
    if mode.is_none() {
        tracing::warn!(
            session_id,
            "Unknown stored chat access mode; using the default"
        );
    }
    mode
}

pub(super) fn record(
    transaction: &rusqlite::Transaction<'_>,
    session_id: &str,
    mode: SessionAccessMode,
    now: i64,
) -> AppResult<()> {
    transaction
        .execute(
            "INSERT INTO chat_access_choices(session_id,mode,chosen_at,sequence)
         VALUES (?1,?2,?3,(SELECT COALESCE(MAX(sequence),0)+1 FROM chat_access_choices))
         ON CONFLICT(session_id) DO UPDATE SET
           mode=excluded.mode, chosen_at=excluded.chosen_at, sequence=excluded.sequence",
            params![session_id, mode_text(mode), now],
        )
        .db()?;
    transaction
        .execute(
            "DELETE FROM chat_access_choices WHERE session_id NOT IN (
           SELECT session_id FROM chat_access_choices ORDER BY sequence DESC LIMIT ?1)",
            [MAX_CHAT_ACCESS_CHOICES as i64],
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn set_chat_access(
        &self,
        session_id: &str,
        mode: SessionAccessMode,
        now: i64,
    ) -> AppResult<()> {
        validate_session(session_id)?;
        if mode.needs_confirmation() {
            return Err(AppError::InvalidRequest(
                "This access mode needs a confirmation.".into(),
            ));
        }
        let mut connection = self.lock();
        let transaction = connection.transaction().db()?;
        transaction
            .execute(
                "DELETE FROM chat_access_confirmations WHERE session_id=?1",
                [session_id],
            )
            .db()?;
        record(&transaction, session_id, mode, now)?;
        transaction.commit().db()?;
        Ok(())
    }

    pub fn prepare_chat_access(
        &self,
        session_id: &str,
        mode: SessionAccessMode,
        now: i64,
    ) -> AppResult<String> {
        validate_session(session_id)?;
        if !mode.needs_confirmation() {
            return Err(AppError::InvalidRequest(
                "This access mode needs no confirmation.".into(),
            ));
        }
        let token = uuid::Uuid::new_v4().to_string();
        let mut connection = self.lock();
        let transaction = connection.transaction().db()?;
        transaction
            .execute(
                "DELETE FROM chat_access_confirmations WHERE expires_at <= ?1",
                [now],
            )
            .db()?;
        transaction
            .execute(
                "INSERT INTO chat_access_confirmations(session_id,mode,token,expires_at)
             VALUES (?1,?2,?3,?4)
             ON CONFLICT(session_id) DO UPDATE SET
               mode=excluded.mode, token=excluded.token, expires_at=excluded.expires_at",
                params![
                    session_id,
                    mode_text(mode),
                    token,
                    now + ACCESS_CONFIRMATION_MILLIS
                ],
            )
            .db()?;
        transaction
            .execute(
                "DELETE FROM chat_access_confirmations WHERE session_id NOT IN (
               SELECT session_id FROM chat_access_confirmations
               ORDER BY expires_at DESC LIMIT ?1)",
                [MAX_PENDING_CONFIRMATIONS as i64],
            )
            .db()?;
        transaction.commit().db()?;
        Ok(token)
    }

    pub fn chat_access_pending(
        &self,
        session_id: &str,
        mode: SessionAccessMode,
        token: &str,
        now: i64,
    ) -> AppResult<bool> {
        validate_session(session_id)?;
        Ok(self
            .lock()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM chat_access_confirmations
             WHERE session_id=?1 AND mode=?2 AND token=?3 AND expires_at > ?4)",
                params![session_id, mode_text(mode), token, now],
                |row| row.get::<_, bool>(0),
            )
            .db()?
            && mode.needs_confirmation())
    }

    pub fn grant_chat_access(
        &self,
        session_id: &str,
        mode: SessionAccessMode,
        token: &str,
        now: i64,
    ) -> AppResult<()> {
        validate_session(session_id)?;
        let mut connection = self.lock();
        let transaction = connection.transaction().db()?;
        transaction
            .execute(
                "DELETE FROM chat_access_confirmations WHERE expires_at <= ?1",
                [now],
            )
            .db()?;
        let spent = transaction.execute(
            "DELETE FROM chat_access_confirmations WHERE session_id=?1 AND mode=?2 AND token=?3",
            params![session_id, mode_text(mode), token],
        ).db()?;
        if spent != 1 || !mode.needs_confirmation() {
            return Err(AppError::InvalidRequest(
                "This confirmation is missing, used or expired. Confirm again.".into(),
            ));
        }
        record(&transaction, session_id, mode, now)?;
        transaction.commit().db()?;
        Ok(())
    }

    pub(crate) fn clear_chat_access(&self, session_id: &str) -> AppResult<bool> {
        validate_session(session_id)?;
        let mut connection = self.lock();
        let transaction = connection.transaction().db()?;
        transaction
            .execute(
                "DELETE FROM chat_access_confirmations WHERE session_id=?1",
                [session_id],
            )
            .db()?;
        let cleared = transaction
            .execute(
                "DELETE FROM chat_access_choices WHERE session_id=?1",
                [session_id],
            )
            .db()?
            == 1;
        transaction.commit().db()?;
        Ok(cleared)
    }

    pub fn carry_chat_access(
        &self,
        earlier: &str,
        session: &str,
        now: i64,
    ) -> AppResult<Option<SessionAccessMode>> {
        validate_session(earlier)?;
        validate_session(session)?;
        let mut connection = self.lock();
        let transaction = connection.transaction().db()?;
        let chosen = |id: &str| {
            transaction
                .query_row(
                    "SELECT mode FROM chat_access_choices WHERE session_id=?1",
                    [id],
                    |row| row.get::<_, String>(0),
                )
                .optional()
        };
        if chosen(session).db()?.is_some() {
            return Ok(None);
        }
        let Some(mode) = chosen(earlier)
            .db()?
            .and_then(|text| read_mode(earlier, &text))
            .filter(|mode| !mode.needs_confirmation())
        else {
            return Ok(None);
        };
        record(&transaction, session, mode, now)?;
        transaction.commit().db()?;
        Ok(Some(mode))
    }

    pub fn chat_access(&self, session_id: &str) -> AppResult<Option<SessionAccessMode>> {
        validate_session(session_id)?;
        let text: Option<String> = self
            .lock()
            .query_row(
                "SELECT mode FROM chat_access_choices WHERE session_id=?1",
                [session_id],
                |row| row.get(0),
            )
            .optional()
            .db()?;
        Ok(text.and_then(|text| read_mode(session_id, &text)))
    }

    pub fn newest_chat_access(
        &self,
        chat_id: &str,
        session_ids: &[String],
    ) -> AppResult<Option<SessionAccessMode>> {
        let text: Option<String> = self
            .lock()
            .query_row(
                "SELECT mode FROM (
                   SELECT mode, chosen_at, 1 AS drafted, sequence
                     FROM chat_draft_access_choices WHERE chat_id=?1
                   UNION ALL
                   SELECT mode, chosen_at, 0, sequence FROM chat_access_choices
                     WHERE session_id IN (SELECT value FROM json_each(?2)))
                 ORDER BY chosen_at DESC, drafted DESC, sequence DESC LIMIT 1",
                params![chat_id, serde_json::json!(session_ids).to_string()],
                |row| row.get(0),
            )
            .optional()
            .db()?;
        Ok(text.and_then(|text| read_mode(chat_id, &text)))
    }

    pub(crate) fn retain_chat_access(
        &self,
        exists: impl Fn(&str) -> AppResult<bool>,
    ) -> AppResult<usize> {
        let sessions: Vec<String> = {
            let connection = self.lock();
            let mut statement = connection
                .prepare(
                    "SELECT session_id FROM chat_access_choices
                 UNION SELECT session_id FROM chat_access_confirmations",
                )
                .db()?;
            statement
                .query_map([], |row| row.get(0))
                .db()?
                .collect::<Result<_, _>>()
                .db()?
        };
        let mut forgotten = 0;
        for session in sessions {
            if !exists(&session)? && self.clear_chat_access(&session)? {
                forgotten += 1;
            }
        }
        Ok(forgotten)
    }

    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

pub fn forget_removed_chat_access(
    database: &sage_db::database::Database,
    settings: &SettingsStore,
) {
    let result = settings.retain_chat_access(|session| {
        database
            .connection()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_sessions WHERE id=?1)",
                [session],
                |row| row.get::<_, bool>(0),
            )
            .db()
    });
    if let Err(error) = result {
        tracing::warn!(?error, "Chat access cleanup will retry later");
    }
    let draft_result = settings.retain_chat_draft_access(|chat_id| {
        database
            .connection()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM chats WHERE id=?1)",
                [chat_id],
                |row| row.get::<_, bool>(0),
            )
            .db()
    });
    if let Err(error) = draft_result {
        tracing::warn!(?error, "Chat draft access cleanup will retry later");
    }
    let overview_result = settings.retain_overview_chats(|chat_id| {
        database
            .connection()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM chats WHERE id=?1)",
                [chat_id],
                |row| row.get::<_, bool>(0),
            )
            .db()
    });
    if let Err(error) = overview_result {
        tracing::warn!(?error, "Overview chat cleanup will retry later");
    }
}

#[cfg(test)]
#[path = "chat_access_tests.rs"]
mod tests;
