use rusqlite::params;
use sage_core::{
    error::{AppError, AppResult},
    time::now_millis,
};
use sage_db::error::SqliteResultExt;

use crate::chat_rows::validate_chat_identifier;
use sage_db::database::Database;
use sage_domain::chat::PinChatRequest;

pub trait ChatPinStore {
    fn pin_chat(&self, request: &PinChatRequest) -> AppResult<()>;
    fn set_chat_pinned(&self, request: &PinChatRequest, pinned: bool) -> AppResult<bool>;
}

impl ChatPinStore for Database {
    fn pin_chat(&self, request: &PinChatRequest) -> AppResult<()> {
        crate::side_chat_storage::refuse_persistence(&self.connection(), &request.chat_id)?;
        validate_chat_identifier("Project ID", &request.project_id)?;
        validate_chat_identifier("Chat ID", &request.chat_id)?;
        let mut connection = self.write_connection()?;
        let transaction = connection.transaction().db()?;
        let attached: i64 = transaction
            .query_row(
                "SELECT COUNT(*) FROM workbench_tabs
             WHERE project_id=?1 AND id=?2 AND kind='chat'",
                params![request.project_id, request.chat_id],
                |row| row.get(0),
            )
            .db()?;
        if attached != 1 {
            return Err(AppError::InvalidRequest(
                "Chat is not attached to that Project".into(),
            ));
        }
        let changed = transaction
            .execute(
                "UPDATE workbench_tabs
             SET pinned = CASE WHEN pinned = 0 THEN 1 ELSE 0 END, updated_at = ?3
             WHERE project_id=?1 AND id=?2 AND kind='chat'",
                params![request.project_id, request.chat_id, now_millis()],
            )
            .db()?;
        if changed != 1 {
            return Err(AppError::InvalidRequest(
                "Chat pin could not be saved".into(),
            ));
        }
        transaction.commit().db()?;
        Ok(())
    }

    fn set_chat_pinned(&self, request: &PinChatRequest, pinned: bool) -> AppResult<bool> {
        crate::side_chat_storage::refuse_persistence(&self.connection(), &request.chat_id)?;
        validate_chat_identifier("Project ID", &request.project_id)?;
        validate_chat_identifier("Chat ID", &request.chat_id)?;
        let mut connection = self.write_connection()?;
        let transaction = connection.transaction().db()?;
        let attached: i64 = transaction
            .query_row(
                "SELECT COUNT(*) FROM workbench_tabs
             WHERE project_id=?1 AND id=?2 AND kind='chat'",
                params![request.project_id, request.chat_id],
                |row| row.get(0),
            )
            .db()?;
        if attached != 1 {
            return Err(AppError::InvalidRequest(
                "Chat is not attached to that Project".into(),
            ));
        }
        let target: i64 = i64::from(pinned);
        let changed = transaction
            .execute(
                "UPDATE workbench_tabs
             SET pinned = ?3, updated_at = ?4
             WHERE project_id=?1 AND id=?2 AND kind='chat' AND pinned != ?3",
                params![request.project_id, request.chat_id, target, now_millis()],
            )
            .db()?;
        transaction.commit().db()?;
        Ok(changed > 0)
    }
}
