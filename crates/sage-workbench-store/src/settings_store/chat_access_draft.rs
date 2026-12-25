use rusqlite::params;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use sage_db::query::Query;

use super::SettingsStore;
use super::chat_access::{MAX_CHAT_ACCESS_CHOICES, mode_text, read_mode};

const MAX_CHAT_ID_BYTES: usize = 256;
const MAX_BINDING_ID_BYTES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatDraftAccessChoice {
    pub chat_id: String,
    pub binding_id: String,
    pub mode: SessionAccessMode,
    pub chosen_at: i64,
}

fn validate_chat(chat_id: &str) -> AppResult<()> {
    if chat_id.is_empty() || chat_id.len() > MAX_CHAT_ID_BYTES {
        return Err(AppError::InvalidRequest("Chat ID is invalid.".into()));
    }
    Ok(())
}

fn validate_binding(binding_id: &str) -> AppResult<()> {
    if binding_id.is_empty() || binding_id.len() > MAX_BINDING_ID_BYTES {
        return Err(AppError::InvalidRequest("Binding ID is invalid.".into()));
    }
    Ok(())
}

impl SettingsStore {
    /// Persists a pre-session draft access choice keyed by `chat_id`.
    ///
    /// A draft row records only the user's intent before session 1 exists; it
    /// never writes a permissive `chat_access_choices` grant directly.
    pub fn set_chat_draft_access(
        &self,
        chat_id: &str,
        binding_id: &str,
        mode: SessionAccessMode,
        now: i64,
    ) -> AppResult<()> {
        validate_chat(chat_id)?;
        validate_binding(binding_id)?;
        let mut connection = self.lock();
        let transaction = connection.transaction().db()?;
        transaction.run(
            "INSERT INTO chat_draft_access_choices(chat_id,binding_id,mode,chosen_at,sequence)
             VALUES (?1,?2,?3,?4,(SELECT COALESCE(MAX(sequence),0)+1
             FROM chat_draft_access_choices))
             ON CONFLICT(chat_id) DO UPDATE SET
               binding_id=excluded.binding_id,
               mode=excluded.mode,
               chosen_at=excluded.chosen_at,
               sequence=excluded.sequence",
            params![chat_id, binding_id, mode_text(mode), now],
        )?;
        transaction.run(
            "DELETE FROM chat_draft_access_choices WHERE chat_id NOT IN (
               SELECT chat_id FROM chat_draft_access_choices ORDER BY sequence DESC LIMIT ?1)",
            [MAX_CHAT_ACCESS_CHOICES as i64],
        )?;
        transaction.commit().db()
    }

    pub fn chat_draft_access(&self, chat_id: &str) -> AppResult<Option<ChatDraftAccessChoice>> {
        validate_chat(chat_id)?;
        let row: Option<(String, String, i64)> = self.lock().maybe(
            "SELECT binding_id, mode, chosen_at FROM chat_draft_access_choices WHERE chat_id=?1",
            [chat_id],
            |row| row.try_into(),
        )?;
        let Some((binding_id, mode_raw, chosen_at)) = row else {
            return Ok(None);
        };
        Ok(
            read_mode(chat_id, &mode_raw).map(|mode| ChatDraftAccessChoice {
                chat_id: chat_id.to_owned(),
                binding_id,
                mode,
                chosen_at,
            }),
        )
    }

    pub fn clear_chat_draft_access(&self, chat_id: &str) -> AppResult<bool> {
        validate_chat(chat_id)?;
        let cleared = self.lock().run(
            "DELETE FROM chat_draft_access_choices WHERE chat_id=?1",
            [chat_id],
        )? == 1;
        Ok(cleared)
    }

    pub(super) fn retain_chat_draft_access(
        &self,
        exists: impl Fn(&str) -> AppResult<bool>,
    ) -> AppResult<usize> {
        let chats: Vec<String> = {
            let connection = self.lock();
            connection.rows("SELECT chat_id FROM chat_draft_access_choices", [], |row| {
                row.get(0)
            })?
        };
        let mut forgotten = 0;
        for chat in chats {
            if !exists(&chat)? && self.clear_chat_draft_access(&chat)? {
                forgotten += 1;
            }
        }
        Ok(forgotten)
    }
}
