use rusqlite::params;
use sage_core::{
    error::{AppError, AppResult},
    time::now_millis,
};
use sage_db::error::SqliteResultExt;
use sage_db::query::Query;

use crate::chat_rows::validate_chat_identifier;
use sage_db::database::Database;
use sage_domain::chat::PinChatRequest;

pub trait ChatPinStore {
    fn pin_chat(&self, request: &PinChatRequest) -> AppResult<()>;
    fn set_chat_pinned(&self, request: &PinChatRequest, pinned: bool) -> AppResult<bool>;
}

impl ChatPinStore for Database {
    fn pin_chat(&self, request: &PinChatRequest) -> AppResult<()> {
        save_pin(self, request, "CASE WHEN pinned = 0 THEN 1 ELSE 0 END").map(drop)
    }

    fn set_chat_pinned(&self, request: &PinChatRequest, pinned: bool) -> AppResult<bool> {
        save_pin(self, request, if pinned { "1" } else { "0" })
    }
}

/// Reports whether the pin changed.
fn save_pin(database: &Database, request: &PinChatRequest, pinned: &str) -> AppResult<bool> {
    crate::side_chat_storage::refuse_persistence(&database.connection(), &request.chat_id)?;
    validate_chat_identifier("Project ID", &request.project_id)?;
    validate_chat_identifier("Chat ID", &request.chat_id)?;
    let mut connection = database.write_connection()?;
    let transaction = connection.transaction().db()?;
    let attached: i64 = transaction.one(
        "SELECT COUNT(*) FROM workbench_tabs
             WHERE project_id=?1 AND id=?2 AND kind='chat'",
        params![request.project_id, request.chat_id],
        |row| row.get(0),
    )?;
    if attached != 1 {
        return Err(AppError::InvalidRequest(
            "Chat is not attached to that Project".into(),
        ));
    }
    let changed = transaction.run(
        &format!(
            "UPDATE workbench_tabs SET pinned = {pinned}, updated_at = ?3
                 WHERE project_id=?1 AND id=?2 AND kind='chat' AND pinned != {pinned}"
        ),
        params![request.project_id, request.chat_id, now_millis()],
    )?;
    transaction.commit().db()?;
    Ok(changed > 0)
}
