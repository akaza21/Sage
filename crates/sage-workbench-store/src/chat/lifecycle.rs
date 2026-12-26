use rusqlite::params;
use sage_db::query::Query;
pub(crate) mod create;
pub(crate) use create::insert_new_chat;
use sage_acp_core::{ChatTitleSource, canonical_chat_title};
use sage_core::{
    error::{AppResult, refuse},
    time::now_millis,
};

use crate::{
    workbench::persistence::persist_layout_in, workbench::restore::validate_tab_projection,
};
use sage_db::database::Database;
use sage_domain::chat::RenameChatRequest;

use crate::chat_rows::validate_chat_identifier;

pub fn rename_chat(database: &Database, request: &RenameChatRequest) -> AppResult<()> {
    crate::side_chat_storage::refuse_persistence(&database.connection(), &request.chat_id)?;
    validate_chat_identifier("Project ID", &request.project_id)?;
    validate_chat_identifier("Chat ID", &request.chat_id)?;
    let title = canonical_chat_title(&request.title)?;
    database.change(|transaction| {
        if crate::project_registry::is_active_project(transaction, &request.project_id)? {
            if request.current_layout.project_id != request.project_id {
                return refuse("Chat rename layout does not belong to the requested Project");
            }
            validate_tab_projection(&request.current_layout.tabs)?;
            if !request
                .current_layout
                .tabs
                .iter()
                .any(|tab| tab.id == request.chat_id && tab.kind == "chat")
            {
                return refuse("Chat rename target is not attached to the current layout");
            }
            persist_layout_in(transaction, &request.current_layout)?;
        }
        apply_chat_title(transaction, request, &title)
    })
}

fn apply_chat_title(
    transaction: &rusqlite::Transaction<'_>,
    request: &RenameChatRequest,
    title: &str,
) -> AppResult<()> {
    let chat_exists: bool = transaction.value(
        "SELECT EXISTS(
           SELECT 1 FROM chats WHERE project_id=?1 AND id=?2
         )",
        params![request.project_id, request.chat_id],
    )?;
    if !chat_exists {
        return refuse("Chat does not belong to that Project");
    }
    let attached_tab_id = transaction.value::<String>(
        "SELECT tab_id FROM chat_tabs WHERE project_id=?1 AND chat_id=?2",
        params![request.project_id, request.chat_id],
    )?;
    let now = now_millis();
    require_one(
        transaction.run(
            "UPDATE chats SET title=?3,title_source=?4
             WHERE project_id=?1 AND id=?2",
            params![
                request.project_id,
                request.chat_id,
                title,
                ChatTitleSource::User.as_str()
            ],
        )?,
        "Chat disappeared during rename",
    )?;
    require_one(
        transaction.run(
            "UPDATE workbench_tabs SET title=?4,updated_at=?5
             WHERE project_id=?1 AND id=?2 AND kind='chat'
               AND EXISTS(
                 SELECT 1 FROM chat_tabs
                 WHERE project_id=?1 AND chat_id=?3 AND tab_id=?2
               )",
            params![
                request.project_id,
                attached_tab_id,
                request.chat_id,
                title,
                now
            ],
        )?,
        "attached Chat tab disappeared during rename",
    )?;
    Ok(())
}

fn require_one(changed: usize, message: &str) -> AppResult<()> {
    if changed != 1 {
        return refuse(message);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
