use rusqlite::{OptionalExtension, params};
use sage_core::{
    error::{AppError, AppResult},
    time::now_millis,
};
use sage_db::error::SqliteResultExt;

use crate::{chat_rows::validate_chat_identifier, workbench::persistence::persist_layout_in};
use sage_db::database::Database;
use sage_domain::chat::MoveChatRequest;

const MAX_CHATS_PER_PROJECT: i64 = 512;

mod legacy_welcome;
mod session_move;

pub trait ChatMoveStore {
    fn move_chat(&self, request: &MoveChatRequest) -> AppResult<()>;
}

impl ChatMoveStore for Database {
    fn move_chat(&self, request: &MoveChatRequest) -> AppResult<()> {
        let _private_storage = crate::private_chat::lock_storage();
        crate::private_chat::require_user_target(self, &request.target_project_id)?;
        crate::side_chat_storage::refuse_persistence(&self.connection(), &request.chat_id)?;
        validate_chat_identifier("Project ID", &request.project_id)?;
        validate_chat_identifier("Chat ID", &request.chat_id)?;
        validate_chat_identifier("Target Project ID", &request.target_project_id)?;
        if request.project_id == request.target_project_id {
            return Err(AppError::InvalidRequest(
                "Chat already belongs to that Project".into(),
            ));
        }
        crate::private_chat::require_empty_source(self, &request.project_id)?;
        let mut connection = self.write_connection()?;
        let transaction = connection.transaction().db()?;
        move_chat_in(&transaction, request)?;
        transaction.commit().db()?;
        Ok(())
    }
}

pub(crate) fn move_chat_in(
    transaction: &rusqlite::Transaction<'_>,
    request: &MoveChatRequest,
) -> AppResult<()> {
    let side_threads = transaction
        .prepare(
            "SELECT id FROM workbench_tabs
             WHERE project_id=?1 AND kind='chat'
               AND json_extract(metadata_json,'$.parentChatId')=?2
               AND json_extract(metadata_json,'$.ephemeral') IS NOT 1
             ORDER BY position",
        )
        .db()?
        .query_map(params![request.project_id, request.chat_id], |row| {
            row.get::<_, String>(0)
        })
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()?;
    for chat_id in side_threads {
        let side_thread = MoveChatRequest {
            chat_id,
            ..request.clone()
        };
        move_one_chat_in(transaction, &side_thread)?;
    }
    move_one_chat_in(transaction, request)
}

fn move_one_chat_in(
    transaction: &rusqlite::Transaction<'_>,
    request: &MoveChatRequest,
) -> AppResult<()> {
    crate::side_chat_storage::refuse_parent_removal(
        transaction,
        &request.project_id,
        &request.chat_id,
    )?;
    let has_lineage: bool = transaction
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM chat_lineage
                WHERE (child_project_id=?1 AND child_chat_id=?2)
                   OR (parent_project_id=?1 AND parent_chat_id=?2)
            )",
            params![request.project_id, request.chat_id],
            |row| row.get(0),
        )
        .db()?;
    if has_lineage {
        return Err(AppError::InvalidRequest(
            "This chat was forked, so it can't be moved to another project yet.".into(),
        ));
    }
    let has_delegated: bool = transaction
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM delegated_subthreads
                WHERE project_id=?1 AND (child_chat_id=?2 OR parent_chat_id=?2 OR root_chat_id=?2)
             ) OR EXISTS(
                SELECT 1 FROM delegation_requests
                WHERE project_id=?1 AND parent_chat_id=?2
             ) OR EXISTS(
                SELECT 1 FROM delegation_wakes
                WHERE project_id=?1 AND (parent_chat_id=?2 OR root_chat_id=?2)
             ) OR EXISTS(
                SELECT 1 FROM delegation_root_counters
                WHERE project_id=?1 AND root_chat_id=?2
             )",
            params![request.project_id, request.chat_id],
            |row| row.get(0),
        )
        .db()?;
    if has_delegated {
        return Err(AppError::InvalidRequest(
            "Chats with delegated subthreads cannot move across projects".into(),
        ));
    }
    let active: Option<String> = transaction
        .query_row(
            "SELECT active_project_id FROM app_state WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .db()?;
    let source_is_active = active.as_deref() == Some(request.project_id.as_str());
    if source_is_active {
        if request.current_layout.project_id != request.project_id {
            return Err(AppError::InvalidRequest(
                "Chat layout does not belong to the source Project".into(),
            ));
        }
        persist_layout_in(transaction, &request.current_layout)?;
    }
    let attached: i64 = transaction
        .query_row(
            "SELECT COUNT(*) FROM chat_tabs WHERE project_id=?1 AND chat_id=?2",
            params![request.project_id, request.chat_id],
            |row| row.get(0),
        )
        .db()?;
    if attached != 1 {
        return Err(AppError::InvalidRequest(
            "Chat is not attached to the active Project".into(),
        ));
    }
    let target_exists: bool = transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
            [&request.target_project_id],
            |row| row.get(0),
        )
        .db()?;
    if !target_exists {
        return Err(AppError::InvalidRequest("unknown target Project".into()));
    }
    let sessions: i64 = transaction
        .query_row(
            "SELECT COUNT(*) FROM agent_sessions WHERE project_id=?1 AND chat_id=?2",
            params![request.project_id, request.chat_id],
            |row| row.get(0),
        )
        .db()?;
    let source_is_private = crate::private_chat::is_internal(transaction, &request.project_id)?;
    let welcome = sage_acp_store::legacy_welcome_turn_id(transaction, &request.chat_id).db()?;
    let move_private_sessions = sessions > 0 && source_is_private && welcome.is_none();
    if sessions > 0 && !move_private_sessions && (sessions != 1 || welcome.is_none()) {
        return Err(AppError::InvalidRequest(
            "This thread has already run in this project, so it can't be moved yet.".into(),
        ));
    }
    let target_chats: i64 = transaction
        .query_row(
            "SELECT chat_count FROM acp_project_usage WHERE project_id=?1",
            [&request.target_project_id],
            |row| row.get(0),
        )
        .optional()
        .db()?
        .unwrap_or(0);
    if target_chats >= MAX_CHATS_PER_PROJECT {
        return Err(AppError::ResourceLimit(format!(
            "Target Project has reached its {MAX_CHATS_PER_PROJECT}-Chat limit"
        )));
    }
    let now = now_millis();
    let ordinal: i64 = transaction
        .query_row(
            "SELECT COALESCE(MAX(ordinal),-1)+1 FROM chats WHERE project_id=?1",
            [&request.target_project_id],
            |row| row.get(0),
        )
        .db()?;
    let position: i64 = transaction
        .query_row(
            "SELECT COALESCE(MAX(position),-1)+1 FROM workbench_tabs WHERE project_id=?1",
            [&request.target_project_id],
            |row| row.get(0),
        )
        .db()?;
    transaction
        .execute_batch("PRAGMA defer_foreign_keys = ON")
        .db()?;
    if let Some(turn) = welcome {
        legacy_welcome::move_in(transaction, request, &turn)?;
    } else if move_private_sessions {
        session_move::move_in(transaction, request)?;
    }
    transaction.execute(
            "UPDATE chats SET project_id=?2, ordinal=?3, updated_at=?4 WHERE project_id=?1 AND id=?5",
            params![
                request.project_id,
                request.target_project_id,
                ordinal,
                now,
                request.chat_id
            ],
        ).db()?;
    transaction
        .execute(
            "UPDATE workbench_tabs SET project_id=?2, position=?3, updated_at=?4
             WHERE project_id=?1 AND id=?5",
            params![
                request.project_id,
                request.target_project_id,
                position,
                now,
                request.chat_id
            ],
        )
        .db()?;
    transaction
        .execute(
            "UPDATE chat_tabs SET project_id=?2 WHERE project_id=?1 AND chat_id=?3",
            params![
                request.project_id,
                request.target_project_id,
                request.chat_id
            ],
        )
        .db()?;
    transaction.execute("UPDATE chat_image_artifacts SET project_id=?2 WHERE project_id=?1 AND chat_id=?3 AND session_id IS NULL", params![request.project_id,request.target_project_id,request.chat_id]).db()?;
    transaction
        .execute(
            "UPDATE chat_queued_prompts SET project_id=?2 WHERE project_id=?1 AND chat_id=?3",
            params![
                request.project_id,
                request.target_project_id,
                request.chat_id
            ],
        )
        .db()?;
    transaction
        .execute(
            "UPDATE acp_project_usage SET chat_count = chat_count - 1, revision = revision + 1
             WHERE project_id=?1 AND chat_count > 0",
            [&request.project_id],
        )
        .db()?;
    let target_usage: Option<i64> = transaction
        .query_row(
            "SELECT chat_count FROM acp_project_usage WHERE project_id=?1",
            [&request.target_project_id],
            |row| row.get(0),
        )
        .optional()
        .db()?;
    if target_usage.is_some() {
        transaction
            .execute(
                "UPDATE acp_project_usage SET chat_count = chat_count + 1, revision = revision + 1
                 WHERE project_id=?1",
                [&request.target_project_id],
            )
            .db()?;
    }
    let source_next: Option<String> = transaction
        .query_row(
            "SELECT id FROM workbench_tabs
                 WHERE project_id=?1 AND kind='chat'
                 ORDER BY position, id LIMIT 1",
            [&request.project_id],
            |row| row.get(0),
        )
        .optional()
        .db()?;
    transaction
        .execute(
            "UPDATE project_layouts SET active_tab_id=?2, updated_at=?3
             WHERE project_id=?1 AND active_tab_id=?4",
            params![request.project_id, source_next, now, request.chat_id],
        )
        .db()?;
    transaction
        .execute(
            "UPDATE project_layouts SET active_tab_id=?2, updated_at=?3 WHERE project_id=?1",
            params![request.target_project_id, request.chat_id, now],
        )
        .db()?;
    if source_is_active {
        transaction
            .execute(
                "UPDATE app_state SET active_project_id=?1, updated_at=?2 WHERE singleton=1",
                params![request.target_project_id, now],
            )
            .db()?;
    }
    Ok(())
}
