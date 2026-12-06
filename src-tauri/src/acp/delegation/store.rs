//! Durable SQLite storage for delegated sub-threads (`delegated_subthreads`).

use rusqlite::{Connection, OptionalExtension, params};
use sage_core::{
    error::{AppError, AppResult},
    limits::LIMITS,
    time::now_millis,
};
use sage_db::error::SqliteResultExt;
use uuid::Uuid;

use sage_acp_store::chat_title::{ChatTitleSource, canonical_chat_title};
use sage_acp_store::persisted_limits::MAX_RESTORED_TABS;

pub(crate) use super::store_queries::{
    active_descendant_chat_ids, list_delegated_subthreads, mark_subthread_lifecycle,
    read_delegated_subthread, verify_parent_owns_child,
};
use super::{
    MAX_ACTIVE_CHILDREN_PER_PARENT, MAX_ACTIVE_DELEGATED_GLOBAL, MAX_DELEGATION_DEPTH,
    MAX_SUBTHREADS_PER_PARENT, WorkspaceMode,
};

pub(crate) struct CreateSubthreadInput<'a> {
    pub project_id: &'a str,
    pub parent_chat_id: &'a str,
    pub parent_turn_id: Option<&'a str>,
    pub title: &'a str,
    pub role: &'a str,
    pub binding_id: Option<&'a str>,
    pub model_id: Option<&'a str>,
    pub access_mode: &'a str,
    pub workspace_mode: WorkspaceMode,
}

pub(crate) struct CreatedSubthread {
    pub child_chat_id: String,
    pub root_chat_id: String,
    #[cfg_attr(not(test), expect(dead_code, reason = "verified by store tests"))]
    pub depth: i64,
}

/// Returns the delegation depth of `chat_id` (`0` for a top-level user Chat,
/// `1` for a direct child, `2` for a grandchild).
pub(crate) fn chat_delegation_depth(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
) -> i64 {
    connection
        .query_row(
            "SELECT depth FROM delegated_subthreads WHERE project_id=?1 AND child_chat_id=?2",
            params![project_id, chat_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .ok()
        .flatten()
        .unwrap_or(0)
}

/// Atomically creates a durable child `chats` row + `delegated_subthreads` link
/// without adding the child to `workbench_tabs` until explicitly opened.
pub(crate) fn create_delegated_subthread(
    connection: &mut Connection,
    input: CreateSubthreadInput<'_>,
) -> AppResult<CreatedSubthread> {
    let title = canonical_chat_title(input.title)?;
    let role = input.role.trim();
    if role.len() > 128 || role.chars().any(char::is_control) {
        return Err(AppError::InvalidRequest(
            "Sub-thread role must be at most 128 bytes without control characters".into(),
        ));
    }
    let now = now_millis();
    let transaction = connection.transaction().db()?;

    let parent_exists: bool = transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM chats WHERE project_id=?1 AND id=?2)",
            params![input.project_id, input.parent_chat_id],
            |row| row.get(0),
        )
        .db()?;
    if !parent_exists {
        return Err(AppError::InvalidRequest(
            "Parent Chat does not exist".into(),
        ));
    }

    let parent_meta: Option<(String, i64)> = transaction
        .query_row(
            "SELECT root_chat_id, depth FROM delegated_subthreads WHERE project_id=?1 AND child_chat_id=?2",
            params![input.project_id, input.parent_chat_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .db()?;
    let (root_chat_id, depth) = match parent_meta {
        Some((root, parent_depth)) => (root, parent_depth + 1),
        None => (input.parent_chat_id.to_owned(), 1),
    };
    if depth > MAX_DELEGATION_DEPTH {
        return Err(AppError::ResourceLimit(format!(
            "Delegated sub-threads are bounded to depth {MAX_DELEGATION_DEPTH}"
        )));
    }

    let total_for_parent: i64 = transaction
        .query_row(
            "SELECT COUNT(*) FROM delegated_subthreads WHERE project_id=?1 AND parent_chat_id=?2",
            params![input.project_id, input.parent_chat_id],
            |row| row.get(0),
        )
        .db()?;
    if total_for_parent >= MAX_SUBTHREADS_PER_PARENT {
        return Err(AppError::ResourceLimit(format!(
            "A Chat may own at most {MAX_SUBTHREADS_PER_PARENT} delegated sub-threads"
        )));
    }

    let active_for_parent: i64 = transaction
        .query_row(
            "SELECT COUNT(*) FROM delegated_subthreads
             WHERE project_id=?1 AND parent_chat_id=?2 AND lifecycle='active'
               AND EXISTS(SELECT 1 FROM turns t WHERE t.chat_id=child_chat_id
                 AND t.state NOT IN ('completed','interrupted','cancelled','failed','deliveryUnknown'))",
            params![input.project_id, input.parent_chat_id],
            |row| row.get(0),
        )
        .db()?;
    if active_for_parent >= MAX_ACTIVE_CHILDREN_PER_PARENT {
        return Err(AppError::ResourceLimit(format!(
            "At most {MAX_ACTIVE_CHILDREN_PER_PARENT} delegated sub-threads may run concurrently per parent"
        )));
    }

    let active_global: i64 = transaction
        .query_row(
            "SELECT COUNT(*) FROM delegated_subthreads
             WHERE lifecycle='active'
               AND EXISTS(SELECT 1 FROM turns t WHERE t.chat_id=child_chat_id
                 AND t.state NOT IN ('completed','interrupted','cancelled','failed','deliveryUnknown'))",
            [],
            |row| row.get(0),
        )
        .db()?;
    if active_global >= MAX_ACTIVE_DELEGATED_GLOBAL {
        return Err(AppError::ResourceLimit(format!(
            "At most {MAX_ACTIVE_DELEGATED_GLOBAL} delegated sub-threads may run concurrently globally"
        )));
    }

    if input.workspace_mode == WorkspaceMode::Shared {
        let active_writer: bool = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM delegated_subthreads
                 WHERE project_id=?1 AND workspace_mode='shared' AND lifecycle='active'
                   AND EXISTS(SELECT 1 FROM turns t WHERE t.chat_id=child_chat_id
                     AND t.state NOT IN ('completed','interrupted','cancelled','failed','deliveryUnknown')))",
                [input.project_id],
                |row| row.get(0),
            )
            .db()?;
        if active_writer {
            return Err(AppError::ResourceLimit(
                "Only one active delegated writer may share a Project root at once; use readOnly or wait".into(),
            ));
        }
    }

    let project_chats: i64 = transaction
        .query_row(
            "SELECT chat_count FROM acp_project_usage WHERE project_id=?1",
            [input.project_id],
            |row| row.get(0),
        )
        .db()?;
    let store_chats: i64 = transaction
        .query_row(
            "SELECT chat_count FROM acp_store_usage WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .db()?;
    if project_chats >= LIMITS.durable.chats_per_project as i64
        || store_chats >= LIMITS.durable.chats_global as i64
    {
        return Err(AppError::ResourceLimit(
            "Project or global Chat capacity reached".into(),
        ));
    }

    let ordinal: i64 = transaction
        .query_row(
            "SELECT COALESCE(MAX(ordinal),-1)+1 FROM chats WHERE project_id=?1",
            [input.project_id],
            |row| row.get(0),
        )
        .db()?;
    let child_chat_id = format!("sub-{}", Uuid::new_v4());
    transaction
        .execute(
            "INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at,title_source)
             VALUES (?1,?2,?3,?4,0,?5,?5,?6)",
            params![
                child_chat_id,
                input.project_id,
                ordinal,
                title,
                now,
                ChatTitleSource::User.as_str(),
            ],
        )
        .db()?;
    transaction
        .execute(
            "UPDATE acp_project_usage SET chat_count=chat_count+1,revision=revision+1 WHERE project_id=?1",
            [input.project_id],
        )
        .db()?;
    transaction
        .execute(
            "UPDATE acp_store_usage SET chat_count=chat_count+1,revision=revision+1 WHERE singleton=1",
            [],
        )
        .db()?;
    transaction
        .execute(
            "INSERT INTO delegated_subthreads(
               child_chat_id,project_id,parent_chat_id,root_chat_id,parent_turn_id,
               depth,role,requested_binding_id,requested_model_id,access_mode,
               workspace_mode,lifecycle,created_at,updated_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'active',?12,?12)",
            params![
                child_chat_id,
                input.project_id,
                input.parent_chat_id,
                root_chat_id,
                input.parent_turn_id,
                depth,
                role,
                input.binding_id,
                input.model_id,
                input.access_mode,
                input.workspace_mode.as_str(),
                now,
            ],
        )
        .db()?;
    transaction.commit().db()?;
    Ok(CreatedSubthread {
        child_chat_id,
        root_chat_id,
        depth,
    })
}

/// Ensures a delegated sub-thread is attached to `workbench_tabs` + `chat_tabs`
/// when the user explicitly opens it in the center pane or beside its parent.
pub(crate) fn ensure_subthread_tab_open(
    connection: &mut Connection,
    project_id: &str,
    child_chat_id: &str,
) -> AppResult<(String, String)> {
    let now = now_millis();
    let transaction = connection.transaction().db()?;
    let (parent_chat_id, title): (String, String) = transaction
        .query_row(
            "SELECT d.parent_chat_id, c.title
             FROM delegated_subthreads d
             JOIN chats c ON c.project_id=d.project_id AND c.id=d.child_chat_id
             WHERE d.project_id=?1 AND d.child_chat_id=?2",
            params![project_id, child_chat_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .db()?
        .ok_or_else(|| AppError::InvalidRequest("Delegated sub-thread not found".into()))?;

    let attached: bool = transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM workbench_tabs WHERE project_id=?1 AND id=?2)",
            params![project_id, child_chat_id],
            |row| row.get(0),
        )
        .db()?;
    if !attached {
        let tab_count: i64 = transaction
            .query_row(
                "SELECT COUNT(*) FROM workbench_tabs WHERE project_id=?1",
                [project_id],
                |row| row.get(0),
            )
            .db()?;
        if tab_count >= MAX_RESTORED_TABS as i64 {
            return Err(AppError::ResourceLimit(format!(
                "Close an open tab before opening this sub-thread (limit {MAX_RESTORED_TABS})"
            )));
        }
        let next_pos: i64 = transaction
            .query_row(
                "SELECT COALESCE(MAX(position),-1)+1 FROM workbench_tabs WHERE project_id=?1",
                [project_id],
                |row| row.get(0),
            )
            .db()?;
        transaction
            .execute(
                "INSERT INTO workbench_tabs(
                   id,project_id,kind,title,position,pinned,dirty,status,
                   metadata_json,created_at,updated_at
                 ) VALUES (?1,?2,'chat',?3,?4,0,0,'idle','{}',?5,?5)",
                params![child_chat_id, project_id, title, next_pos, now],
            )
            .db()?;
        transaction
            .execute(
                "INSERT OR IGNORE INTO chat_tabs(project_id,chat_id,tab_id,attached_at)
                 VALUES (?1,?2,?2,?3)",
                params![project_id, child_chat_id, now],
            )
            .db()?;
    }
    transaction.commit().db()?;
    Ok((parent_chat_id, title))
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
