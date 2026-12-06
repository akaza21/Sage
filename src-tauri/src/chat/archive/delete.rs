use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;

use crate::chat::lifecycle::validate_chat_identifier;
use crate::chat::purge::ChatPurgeStore;
use sage_acp_service::service::ChatRuntimeRelease;
use sage_db::database::Database;
use sage_domain::chat::{ChatDeleteRequest, ProjectLayoutRequest};

pub(crate) trait ArchivedChatDeleteStore {
    fn delete_archived_chat(&self, request: &ChatDeleteRequest) -> AppResult<()>;
}

impl ArchivedChatDeleteStore for Database {
    fn delete_archived_chat(&self, request: &ChatDeleteRequest) -> AppResult<()> {
        validate_chat_identifier("Project ID", &request.project_id)?;
        validate_chat_identifier("Chat ID", &request.chat_id)?;
        self.purge_chat(&request.project_id, &request.chat_id, |connection| {
            admit_archived(connection, &request.project_id, &request.chat_id)
        })
    }
}

/// Archived means attached to no tab of any Project.
pub(crate) fn is_archived_chat(
    connection: &Connection,
    project: &str,
    chat: &str,
) -> AppResult<bool> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM chats WHERE project_id=?1 AND id=?2)
           AND NOT EXISTS(SELECT 1 FROM chat_tabs WHERE chat_id=?2)
           AND NOT EXISTS(SELECT 1 FROM workbench_tabs WHERE project_id=?1 AND id=?2)",
            params![project, chat],
            |row| row.get(0),
        )
        .db()
}

pub(super) fn has_running_turn(
    connection: &Connection,
    project: &str,
    chat: &str,
) -> AppResult<bool> {
    connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM turns WHERE project_id=?1 AND chat_id=?2 AND terminal_at IS NULL)",
        params![project, chat],
        |row| row.get(0),
    ).db()
}

pub(super) fn has_queued_prompts(
    connection: &Connection,
    project: &str,
    chat: &str,
) -> AppResult<bool> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_queued_prompts WHERE project_id=?1 AND chat_id=?2)",
            params![project, chat],
            |row| row.get(0),
        )
        .db()
}

/// The delete command releases an idle runtime before this runs.
fn admit_archived(connection: &Connection, project: &str, chat: &str) -> AppResult<()> {
    let state = connection
        .query_row(
            "SELECT
               EXISTS(SELECT 1 FROM chat_tabs WHERE chat_id=?2)
                 OR EXISTS(SELECT 1 FROM workbench_tabs WHERE project_id=?1 AND id=?2),
               EXISTS(SELECT 1 FROM turns
                      WHERE project_id=?1 AND chat_id=?2 AND terminal_at IS NULL),
               EXISTS(SELECT 1 FROM session_runtime_epochs
                      WHERE project_id=?1 AND chat_id=?2
                        AND state IN ('starting','running','terminating')),
               EXISTS(SELECT 1 FROM chat_lineage
                      WHERE parent_project_id=?1 AND parent_chat_id=?2)
             FROM chats WHERE project_id=?1 AND id=?2",
            params![project, chat],
            |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?]),
        )
        .optional()
        .db()?;
    let refusal = match state {
        None => "Chat does not belong to that Project".into(),
        Some([true, ..]) => "Only an archived Chat can be deleted".into(),
        Some([_, true, ..]) => ChatRuntimeRelease::TurnRunning.message("deleting"),
        Some([_, _, true, _]) => ChatRuntimeRelease::Unsettled.message("deleting"),
        Some([_, _, _, true]) => "Delete the Chats forked from this Chat first".into(),
        Some([false, false, false, false]) => return Ok(()),
    };
    Err(AppError::InvalidRequest(refusal))
}

pub(super) fn archived_layout(
    current: &ProjectLayoutRequest,
    chat_id: &str,
) -> AppResult<ProjectLayoutRequest> {
    let mut chats = current
        .tabs
        .iter()
        .filter(|tab| tab.kind == "chat")
        .collect::<Vec<_>>();
    chats.sort_by_key(|tab| tab.position);
    let index = chats
        .iter()
        .position(|tab| tab.id == chat_id)
        .ok_or_else(|| AppError::InvalidRequest("archive target is not a Chat tab".into()))?;
    let next_chat_id = chats
        .get(index + 1)
        .or_else(|| index.checked_sub(1).and_then(|prior| chats.get(prior)))
        .map(|tab| tab.id.clone());
    let mut next = current.clone();
    next.tabs.retain(|tab| {
        tab.id != chat_id
            && !(tab.kind == "browser" && tab.owner_chat_id.as_deref() == Some(chat_id))
    });
    if next
        .active_tab_id
        .as_deref()
        .is_some_and(|id| !next.tabs.iter().any(|tab| tab.id == id))
    {
        next.active_tab_id = next_chat_id;
    }
    Ok(next)
}

#[cfg(test)]
#[path = "delete_tests.rs"]
mod tests;
