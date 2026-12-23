use std::collections::HashSet;

use rusqlite::{OptionalExtension, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;

use crate::{
    chat_rows::{
        MAX_ARCHIVED_CHATS, archived_chats_in, attach_chat_tab_in, validate_chat_identifier,
    },
    side_chat_storage::link_side_thread_in,
    workbench::persistence::persist_layout_in,
    workbench::restore::validate_tab_projection,
};
use sage_acp_store::MAX_RESTORED_TABS;
use sage_db::database::Database;
use sage_domain::chat::{ChatLifecycleRequest, ProjectLayoutRequest, WorkbenchTab};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedThreadChat {
    pub chat_id: String,
    pub main_chat_id: Option<String>,
}

pub trait ChatArchiveStore {
    fn open_thread(&self, project: &str, chat: &str) -> AppResult<Vec<ArchivedThreadChat>>;

    fn archive_chat(&self, request: &ChatLifecycleRequest) -> AppResult<Vec<ArchivedThreadChat>>;

    fn restore_chat(&self, request: &ChatLifecycleRequest) -> AppResult<()> {
        let chat_id = request.chat_id.clone();
        let alone = ArchivedThreadChat {
            chat_id,
            main_chat_id: None,
        };
        self.restore_thread(request, &[alone])
    }

    fn restore_thread(
        &self,
        request: &ChatLifecycleRequest,
        chats: &[ArchivedThreadChat],
    ) -> AppResult<()>;
}

impl ChatArchiveStore for Database {
    fn open_thread(&self, project: &str, chat: &str) -> AppResult<Vec<ArchivedThreadChat>> {
        open_thread_chats(&self.connection(), project, chat)
    }

    fn archive_chat(&self, request: &ChatLifecycleRequest) -> AppResult<Vec<ArchivedThreadChat>> {
        crate::side_chat_storage::refuse_persistence(&self.connection(), &request.chat_id)?;
        validate_chat_identifier("Project ID", &request.project_id)?;
        validate_chat_identifier("Chat ID", &request.chat_id)?;
        let project = &request.project_id;
        let mut connection = self.write_connection()?;
        let transaction = connection.transaction().db()?;
        let chats = open_thread_chats(&transaction, project, &request.chat_id)?;
        for chat in &chats {
            refuse_busy_chat(&transaction, project, &chat.chat_id)?;
        }
        if source_is_active(&transaction, project)? {
            validate_request(request)?;
            let attached = require_exact_attached_chats(&transaction, &request.current_layout)?;
            if !chats.iter().all(|chat| attached.contains(&chat.chat_id)) {
                return Err(AppError::InvalidRequest(
                    "Chat is not attached to the active Project".into(),
                ));
            }
            if attached.len() <= chats.len()
                && !crate::private_chat::is_internal(&transaction, project)?
            {
                return Err(AppError::InvalidRequest(
                    "the last attached chat cannot be archived".into(),
                ));
            }
            let mut next_layout = request.current_layout.clone();
            for chat in &chats {
                next_layout = delete::archived_layout(&next_layout, &chat.chat_id)?;
            }
            persist_layout_in(&transaction, &next_layout)?;
        } else {
            for chat in &chats {
                archive_foreign_chat(&transaction, project, &chat.chat_id)?;
            }
        }
        archived_chats_in(&transaction, project)?;
        transaction.commit().db()?;
        Ok(chats)
    }

    fn restore_thread(
        &self,
        request: &ChatLifecycleRequest,
        chats: &[ArchivedThreadChat],
    ) -> AppResult<()> {
        let project = &request.project_id;
        validate_chat_identifier("Project ID", project)?;
        let mut connection = self.write_connection()?;
        let transaction = connection.transaction().db()?;
        if source_is_active(&transaction, project)? {
            validate_request(request)?;
            let attached = require_exact_attached_chats(&transaction, &request.current_layout)?;
            let mut next_layout = request.current_layout.clone();
            for chat in chats {
                validate_chat_identifier("Chat ID", &chat.chat_id)?;
                if attached.contains(&chat.chat_id) {
                    return Err(AppError::InvalidRequest(
                        "Chat is already attached to the active Project".into(),
                    ));
                }
                restore_tab(&transaction, &mut next_layout, &chat.chat_id)?;
            }
            validate_tab_projection(&next_layout.tabs)?;
            persist_layout_in(&transaction, &next_layout)?;
        } else {
            for chat in chats {
                validate_chat_identifier("Chat ID", &chat.chat_id)?;
                restore_foreign_chat(&transaction, project, &chat.chat_id)?;
            }
        }
        for chat in chats {
            if let Some(main_chat) = &chat.main_chat_id {
                link_side_thread_in(&transaction, project, &chat.chat_id, main_chat)?;
            }
        }
        transaction.commit().db()?;
        Ok(())
    }
}

fn open_thread_chats(
    connection: &rusqlite::Connection,
    project: &str,
    chat: &str,
) -> AppResult<Vec<ArchivedThreadChat>> {
    connection
        .prepare(
            "WITH RECURSIVE side_threads(chat_id,main_chat_id) AS MATERIALIZED (
               SELECT id,json_extract(metadata_json,'$.parentChatId') FROM workbench_tabs
               WHERE project_id=?1 AND kind='chat'
                 AND json_extract(metadata_json,'$.ephemeral') IS NOT 1
             ), thread(chat_id) AS (
               SELECT ?2
             UNION
               SELECT s.chat_id FROM thread t JOIN side_threads s ON s.main_chat_id=t.chat_id
             UNION
               SELECT l.child_chat_id FROM thread t JOIN chat_lineage l
                 ON l.parent_project_id=?1 AND l.child_project_id=?1 AND l.parent_chat_id=t.chat_id
               JOIN chat_tabs c ON c.project_id=?1 AND c.chat_id=l.child_chat_id
             )
             SELECT t.chat_id,s.main_chat_id FROM thread t
             LEFT JOIN side_threads s ON s.chat_id=t.chat_id",
        )
        .db()?
        .query_map(params![project, chat], |row| {
            Ok(ArchivedThreadChat {
                chat_id: row.get(0)?,
                main_chat_id: row.get(1)?,
            })
        })
        .db()?
        .collect::<Result<_, _>>()
        .db()
}

fn refuse_busy_chat(
    transaction: &rusqlite::Transaction<'_>,
    project: &str,
    chat: &str,
) -> AppResult<()> {
    crate::side_chat_storage::refuse_parent_removal(transaction, project, chat)?;
    if delete::has_running_turn(transaction, project, chat)? {
        return Err(AppError::InvalidRequest(
            sage_acp_core::ChatRuntimeRelease::TurnRunning.message("archiving"),
        ));
    }
    if delete::has_queued_prompts(transaction, project, chat)? {
        return Err(AppError::InvalidRequest(
            "Send or remove this Chat's queued prompts before archiving it".into(),
        ));
    }
    Ok(())
}

fn restore_tab(
    transaction: &rusqlite::Transaction<'_>,
    layout: &mut ProjectLayoutRequest,
    chat: &str,
) -> AppResult<()> {
    if layout.tabs.len() >= MAX_RESTORED_TABS {
        return Err(AppError::ResourceLimit(format!(
            "project layout has reached its {MAX_RESTORED_TABS}-tab limit"
        )));
    }
    let title = chat_title_on_project(
        transaction,
        &layout.project_id,
        chat,
        "Chat does not belong to the active Project",
    )?;
    let position = layout
        .tabs
        .iter()
        .map(|tab| tab.position)
        .max()
        .unwrap_or(-1)
        .checked_add(1)
        .ok_or_else(|| AppError::ResourceLimit("tab position is exhausted".into()))?;
    layout.tabs.push(WorkbenchTab {
        id: chat.to_owned(),
        kind: "chat".into(),
        title,
        position,
        pinned: false,
        dirty: false,
        status: Some("idle".into()),
        updated_at: None,
        finished_at: None,
        resource: None,
        repository: None,
        diff_ref: None,
        browser_url: None,
        owner_chat_id: None,
    });
    layout.active_tab_id = Some(chat.to_owned());
    Ok(())
}

fn validate_request(request: &ChatLifecycleRequest) -> AppResult<()> {
    validate_chat_identifier("Project ID", &request.project_id)?;
    validate_chat_identifier("Chat ID", &request.chat_id)?;
    if request.current_layout.project_id != request.project_id {
        return Err(AppError::InvalidRequest(
            "Chat lifecycle layout does not belong to the requested Project".into(),
        ));
    }
    validate_tab_projection(&request.current_layout.tabs)
}

fn source_is_active(transaction: &rusqlite::Transaction<'_>, project_id: &str) -> AppResult<bool> {
    let active = transaction
        .query_row(
            "SELECT active_project_id FROM app_state WHERE singleton=1",
            [],
            |row| row.get::<_, Option<String>>(0),
        )
        .db()?;
    Ok(active.as_deref() == Some(project_id))
}

fn chat_title_on_project(
    transaction: &rusqlite::Transaction<'_>,
    project_id: &str,
    chat_id: &str,
    missing: &'static str,
) -> AppResult<String> {
    transaction
        .query_row(
            "SELECT title FROM chats WHERE project_id=?1 AND id=?2",
            params![project_id, chat_id],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .db()?
        .ok_or_else(|| AppError::InvalidRequest(missing.into()))
}

fn restore_foreign_chat(
    transaction: &rusqlite::Transaction<'_>,
    project_id: &str,
    chat_id: &str,
) -> AppResult<()> {
    let attached: i64 = transaction
        .query_row(
            "SELECT COUNT(*) FROM chat_tabs WHERE project_id=?1 AND chat_id=?2",
            params![project_id, chat_id],
            |row| row.get(0),
        )
        .db()?;
    if attached != 0 {
        return Err(AppError::InvalidRequest(
            "Chat is already attached to that Project".into(),
        ));
    }
    let tab_count: i64 = transaction
        .query_row(
            "SELECT COUNT(*) FROM workbench_tabs WHERE project_id=?1",
            [project_id],
            |row| row.get(0),
        )
        .db()?;
    if tab_count >= MAX_RESTORED_TABS as i64 {
        return Err(AppError::ResourceLimit(format!(
            "project layout has reached its {MAX_RESTORED_TABS}-tab limit"
        )));
    }
    let title = chat_title_on_project(
        transaction,
        project_id,
        chat_id,
        "Chat does not belong to that Project",
    )?;
    let now = sage_core::time::now_millis();
    let position: i64 = transaction
        .query_row(
            "SELECT COALESCE(MAX(position),-1)+1 FROM workbench_tabs WHERE project_id=?1",
            [project_id],
            |row| row.get(0),
        )
        .db()?;
    transaction
        .execute(
            "INSERT INTO workbench_tabs
         (id, project_id, kind, title, position, pinned, dirty, status,
          metadata_json, created_at, updated_at)
         VALUES (?1, ?2, 'chat', ?3, ?4, 0, 0, 'idle', '{}', ?5, ?5)",
            params![chat_id, project_id, title, position, now],
        )
        .db()?;
    attach_chat_tab_in(transaction, project_id, chat_id, now)?;
    transaction
        .execute(
            "UPDATE project_layouts SET active_tab_id=?2, updated_at=?3 WHERE project_id=?1",
            params![project_id, chat_id, now],
        )
        .db()?;
    Ok(())
}

fn archive_foreign_chat(
    transaction: &rusqlite::Transaction<'_>,
    project_id: &str,
    chat_id: &str,
) -> AppResult<()> {
    let attached: i64 = transaction
        .query_row(
            "SELECT COUNT(*) FROM chat_tabs WHERE project_id=?1",
            [project_id],
            |row| row.get(0),
        )
        .db()?;
    if attached <= 1 && !crate::private_chat::is_internal(transaction, project_id)? {
        return Err(AppError::InvalidRequest(
            "the last attached chat cannot be archived".into(),
        ));
    }
    let tab_id: Option<String> = transaction
        .query_row(
            "SELECT tab_id FROM chat_tabs WHERE project_id=?1 AND chat_id=?2",
            params![project_id, chat_id],
            |row| row.get(0),
        )
        .optional()
        .db()?;
    let Some(tab_id) = tab_id else {
        return Err(AppError::InvalidRequest(
            "Chat is not attached to that Project".into(),
        ));
    };
    let now = sage_core::time::now_millis();
    transaction
        .execute(
            "DELETE FROM chat_tabs WHERE project_id=?1 AND chat_id=?2",
            params![project_id, chat_id],
        )
        .db()?;
    transaction
        .execute(
            "DELETE FROM workbench_tabs WHERE project_id=?1 AND ((id=?2 AND kind='chat') OR (kind='browser' AND json_extract(metadata_json,'$.ownerChatId')=?3))",
            params![project_id, tab_id, chat_id],
        )
        .db()?;
    let source_next: Option<String> = transaction
        .query_row(
            "SELECT id FROM workbench_tabs
             WHERE project_id=?1 AND kind='chat'
             ORDER BY position, id LIMIT 1",
            [project_id],
            |row| row.get(0),
        )
        .optional()
        .db()?;
    transaction
        .execute(
            "UPDATE project_layouts SET active_tab_id=?2, updated_at=?3
         WHERE project_id=?1 AND (active_tab_id=?4 OR (active_tab_id IS NOT NULL AND active_tab_id NOT IN (SELECT id FROM workbench_tabs WHERE project_id=?1)))",
            params![project_id, source_next, now, chat_id],
        )
        .db()?;
    Ok(())
}

fn require_exact_attached_chats(
    transaction: &rusqlite::Transaction<'_>,
    layout: &ProjectLayoutRequest,
) -> AppResult<HashSet<String>> {
    let requested = layout
        .tabs
        .iter()
        .filter(|tab| tab.kind == "chat")
        .map(|tab| tab.id.clone())
        .collect::<HashSet<_>>();
    let mut statement = transaction
        .prepare("SELECT chat_id FROM chat_tabs WHERE project_id=?1 ORDER BY chat_id LIMIT ?2")
        .db()?;
    let rows = statement
        .query_map(
            params![layout.project_id, MAX_ARCHIVED_CHATS as i64 + 1],
            |row| row.get::<_, String>(0),
        )
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()?;
    if rows.len() > MAX_ARCHIVED_CHATS {
        return Err(AppError::ResourceLimit(format!(
            "Project exceeds its {MAX_ARCHIVED_CHATS}-attached-Chat limit"
        )));
    }
    let durable = rows.into_iter().collect::<HashSet<_>>();
    if requested != durable {
        return Err(AppError::InvalidRequest(
            "Chat attachments changed before the requested transition".into(),
        ));
    }
    Ok(durable)
}

pub(crate) mod delete;

#[cfg(test)]
mod tests;
