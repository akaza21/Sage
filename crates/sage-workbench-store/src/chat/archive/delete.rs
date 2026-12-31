use rusqlite::{Connection, params};
use sage_core::error::{AppError, AppResult, refuse};
use sage_db::query::Query;

use crate::chat::purge::purge_chats;
use crate::chat_rows::validate_chat_identifier;
use sage_acp_core::ChatRuntimeRelease;
use sage_db::database::Database;
use sage_domain::chat::{ChatDeleteRequest, ProjectLayoutRequest};

pub trait ArchivedChatDeleteStore {
    fn delete_archived_chat(&self, request: &ChatDeleteRequest) -> AppResult<()> {
        self.delete_archived_chats(&request.project_id, &[&request.chat_id])
    }

    fn admit_archived_delete(&self, project: &str, chats: &[&str]) -> AppResult<()>;

    fn delete_archived_chats(&self, project: &str, chats: &[&str]) -> AppResult<()>;
}

impl ArchivedChatDeleteStore for Database {
    fn admit_archived_delete(&self, project: &str, chats: &[&str]) -> AppResult<()> {
        validate_chat_identifier("Project ID", project)?;
        for chat in chats {
            validate_chat_identifier("Chat ID", chat)?;
        }
        admit_archived(&self.connection(), project, chats)
    }

    fn delete_archived_chats(&self, project: &str, chats: &[&str]) -> AppResult<()> {
        self.admit_archived_delete(project, chats)?;
        purge_chats(self, project, chats, |connection| {
            admit_archived(connection, project, chats)
        })
    }
}

pub fn is_archived_chat(database: &Database, project: &str, chat: &str) -> AppResult<bool> {
    database.connection().value(
        "SELECT EXISTS(SELECT 1 FROM chats WHERE project_id=?1 AND id=?2)
           AND NOT EXISTS(SELECT 1 FROM chat_tabs WHERE chat_id=?2)
           AND NOT EXISTS(SELECT 1 FROM workbench_tabs WHERE project_id=?1 AND id=?2)",
        params![project, chat],
    )
}

pub fn is_in_archived_thread(database: &Database, chat: &str) -> AppResult<bool> {
    database.connection().one(
        "SELECT NOT EXISTS(SELECT 1 FROM chat_tabs WHERE chat_id=COALESCE(
           (SELECT root_chat_id FROM delegated_subthreads WHERE child_chat_id=?1),?1))",
        [chat],
        |row| row.get(0),
    )
}

pub fn listed_chat_keys(
    database: &Database,
) -> AppResult<std::collections::HashSet<(String, String)>> {
    let rows = database.connection().rows(
        "SELECT c.project_id, c.id
         FROM chats c
         WHERE EXISTS(
             SELECT 1 FROM chat_tabs t
             WHERE t.chat_id = COALESCE(
                 (SELECT d.root_chat_id FROM delegated_subthreads d WHERE d.child_chat_id = c.id),
                 c.id
             )
         )",
        [],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )?;
    Ok(rows.into_iter().collect())
}

pub(super) fn has_running_turn(
    connection: &Connection,
    project: &str,
    chat: &str,
) -> AppResult<bool> {
    connection.value(
        "SELECT EXISTS(SELECT 1 FROM turns WHERE project_id=?1 AND chat_id=?2
            AND terminal_at IS NULL)",
        params![project, chat],
    )
}

pub(super) fn has_queued_prompts(
    connection: &Connection,
    project: &str,
    chat: &str,
) -> AppResult<bool> {
    connection.value(
        "SELECT EXISTS(SELECT 1 FROM chat_queued_prompts WHERE project_id=?1 AND chat_id=?2)",
        params![project, chat],
    )
}

fn admit_archived(connection: &Connection, project: &str, chats: &[&str]) -> AppResult<()> {
    let together = serde_json::json!(chats).to_string();
    chats
        .iter()
        .try_for_each(|chat| admit_archived_chat(connection, project, chat, &together))
}

fn admit_archived_chat(
    connection: &Connection,
    project: &str,
    chat: &str,
    together: &str,
) -> AppResult<()> {
    let state = connection.maybe(
        "SELECT
               EXISTS(SELECT 1 FROM chat_tabs WHERE chat_id=?2)
                 OR EXISTS(SELECT 1 FROM workbench_tabs WHERE project_id=?1 AND id=?2),
               EXISTS(SELECT 1 FROM turns
                      WHERE project_id=?1 AND chat_id=?2 AND terminal_at IS NULL),
               EXISTS(SELECT 1 FROM session_runtime_epochs
                      WHERE project_id=?1 AND chat_id=?2
                        AND state IN ('starting','running','terminating')),
               EXISTS(SELECT 1 FROM chat_lineage
                      WHERE parent_project_id=?1 AND parent_chat_id=?2
                        AND child_chat_id NOT IN (SELECT value FROM json_each(?3)))
             FROM chats WHERE project_id=?1 AND id=?2",
        params![project, chat, together],
        |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?]),
    )?;
    let refusal = match state {
        None => "Chat does not belong to that Project".into(),
        Some([true, ..]) => "Only an archived Chat can be deleted".into(),
        Some([_, true, ..]) => ChatRuntimeRelease::TurnRunning.message("deleting"),
        Some([_, _, true, _]) => ChatRuntimeRelease::Unsettled.message("deleting"),
        Some([_, _, _, true]) => "Delete the Chats forked from this Chat first".into(),
        Some([false, false, false, false]) => return Ok(()),
    };
    refuse(refusal)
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
