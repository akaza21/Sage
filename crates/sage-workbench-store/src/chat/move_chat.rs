use rusqlite::params;
use sage_core::{
    error::{AppError, AppResult, refuse},
    time::now_millis,
};
use sage_db::error::SqliteResultExt;
use sage_db::query::Query;

use crate::{
    chat_rows::{
        chat_is_attached, first_chat_tab, next_tab_position, show_chat_tab,
        validate_chat_identifier,
    },
    project_registry::{is_active_project, project_exists},
    workbench::persistence::persist_layout_in,
};
use sage_db::database::Database;
use sage_domain::chat::MoveChatRequest;

const MAX_CHATS_PER_PROJECT: i64 = sage_core::limits::LIMITS.durable.chats_per_project as i64;

mod legacy_welcome;
mod session_move;

pub fn move_chat(database: &Database, request: &MoveChatRequest) -> AppResult<()> {
    let _private_storage = crate::private_chat::lock_storage();
    crate::private_chat::require_user_target(database, &request.target_project_id)?;
    crate::side_chat_storage::refuse_persistence(&database.connection(), &request.chat_id)?;
    validate_chat_identifier("Project ID", &request.project_id)?;
    validate_chat_identifier("Chat ID", &request.chat_id)?;
    validate_chat_identifier("Target Project ID", &request.target_project_id)?;
    if request.project_id == request.target_project_id {
        return refuse("Chat already belongs to that Project");
    }
    crate::private_chat::require_empty_source(database, &request.project_id)?;
    let moved = database.change(|transaction| move_chat_in(transaction, request))?;
    move_sidecars(
        database,
        &request.project_id,
        &request.target_project_id,
        &moved,
    );
    Ok(())
}

pub(crate) fn move_sidecars(
    database: &Database,
    source_project_id: &str,
    target_project_id: &str,
    moved_chats: &[String],
) {
    for chat_id in moved_chats {
        if let Err(err) =
            database
                .artifacts()
                .move_chat(source_project_id, target_project_id, chat_id)
        {
            tracing::warn!(
                source_project = %source_project_id,
                target_project = %target_project_id,
                chat_id = %chat_id,
                error = %err,
                "failed to move artifacts with chat"
            );
        }
        if let Err(err) =
            database
                .chat_search_index()
                .move_chat(source_project_id, target_project_id, chat_id)
        {
            tracing::warn!(
                source_project = %source_project_id,
                target_project = %target_project_id,
                chat_id = %chat_id,
                error = %err,
                "failed to move search index entries with chat"
            );
        }
    }
    database.bump_items_change_epoch();
}

pub(crate) fn move_chat_in(
    transaction: &rusqlite::Transaction<'_>,
    request: &MoveChatRequest,
) -> AppResult<Vec<String>> {
    let side_threads = transaction.values::<String>(
        "SELECT id FROM workbench_tabs
             WHERE project_id=?1 AND kind='chat'
               AND json_extract(metadata_json,'$.parentChatId')=?2
               AND json_extract(metadata_json,'$.ephemeral') IS NOT 1
             ORDER BY position",
        params![request.project_id, request.chat_id],
    )?;
    let mut moved = Vec::with_capacity(side_threads.len() + 1);
    for chat_id in side_threads {
        let side_thread = MoveChatRequest {
            chat_id: chat_id.clone(),
            ..request.clone()
        };
        move_one_chat_in(transaction, &side_thread)?;
        moved.push(chat_id);
    }
    move_one_chat_in(transaction, request)?;
    moved.push(request.chat_id.clone());
    let _ = sage_acp_store::sync_dirty_thread_summaries_in(transaction, 64);
    Ok(moved)
}

fn has_history(
    transaction: &rusqlite::Transaction<'_>,
    project: &str,
    chat: &str,
) -> AppResult<bool> {
    transaction.value(
        "SELECT EXISTS(SELECT 1 FROM turns WHERE project_id=?1 AND chat_id=?2)
           OR EXISTS(SELECT 1 FROM acp_imported_histories i
             JOIN agent_sessions s ON s.id=i.session_id
             WHERE s.project_id=?1 AND s.chat_id=?2)",
        [project, chat],
    )
}

fn move_one_chat_in(
    transaction: &rusqlite::Transaction<'_>,
    request: &MoveChatRequest,
) -> AppResult<()> {
    let (source, target) = (&request.project_id, &request.target_project_id);
    let chat = &request.chat_id;
    crate::side_chat_storage::refuse_parent_removal(transaction, source, chat)?;
    for (kept_by, refusal) in [
        (
            "SELECT EXISTS(
                SELECT 1 FROM chat_lineage
                WHERE (child_project_id=?1 AND child_chat_id=?2)
                   OR (parent_project_id=?1 AND parent_chat_id=?2)
             )",
            "This chat was forked, so it can't be moved to another project yet.",
        ),
        (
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
            "Chats with delegated subthreads cannot move across projects",
        ),
    ] {
        if transaction.value(kept_by, [source, chat])? {
            return refuse(refusal);
        }
    }
    let source_is_active = is_active_project(transaction, source)?;
    if source_is_active {
        if request.current_layout.project_id != *source {
            return refuse("Chat layout does not belong to the source Project");
        }
        persist_layout_in(transaction, &request.current_layout)?;
    }
    if !chat_is_attached(transaction, source, chat)? {
        return refuse("Chat is not attached to the active Project");
    }
    if !project_exists(transaction, target)? {
        return refuse("unknown target Project");
    }
    let sessions: i64 = transaction.value(
        "SELECT COUNT(*) FROM agent_sessions WHERE project_id=?1 AND chat_id=?2",
        [source, chat],
    )?;
    let welcome = sage_acp_store::legacy_welcome_turn_id(transaction, chat).db()?;
    let can_move = match (&welcome, sessions) {
        (_, 0) | (Some(_), 1) => true,
        (Some(_), _) => false,
        (None, _) => {
            crate::private_chat::is_internal(transaction, source)?
                || !has_history(transaction, source, chat)?
        }
    };
    if !can_move {
        return refuse("This thread has already run in this project, so it can't be moved yet.");
    }
    let target_is_full = transaction
        .maybe(
            "SELECT chat_count>=?2 FROM acp_project_usage WHERE project_id=?1",
            params![target, MAX_CHATS_PER_PROJECT],
            |row| row.get(0),
        )?
        .unwrap_or(false);
    if target_is_full {
        return Err(AppError::ResourceLimit(format!(
            "That project is full. It can hold {MAX_CHATS_PER_PROJECT} threads, archived ones \
             included. Delete one there, then try again."
        )));
    }
    let now = now_millis();
    let position = next_tab_position(transaction, target)?;
    transaction.script("PRAGMA defer_foreign_keys = ON")?;
    if sessions > 0 || welcome.is_some() {
        let owners = [source, target, chat].map(String::as_str);
        transaction.run(
            "INSERT INTO acp_chat_project_moves(singleton, source_project_id, target_project_id, chat_id)
             VALUES(1, ?1, ?2, ?3)",
            owners,
        )?;
        match welcome {
            Some(turn) => legacy_welcome::move_in(transaction, owners, &turn)?,
            None => session_move::move_in(transaction, owners)?,
        }
        transaction.run("DELETE FROM acp_chat_project_moves WHERE singleton = 1", [])?;
    }
    transaction.run(
        "UPDATE chats SET project_id=?2, updated_at=?4,
           ordinal=(SELECT COALESCE(MAX(ordinal),-1)+1 FROM chats WHERE project_id=?2)
         WHERE project_id=?1 AND id=?3",
        params![source, target, chat, now],
    )?;
    transaction.run(
        "UPDATE workbench_tabs SET project_id=?2, position=?4, updated_at=?5
         WHERE project_id=?1 AND id=?3",
        params![source, target, chat, position, now],
    )?;
    for owned in [
        "UPDATE chat_tabs SET project_id=?2 WHERE project_id=?1 AND chat_id=?3",
        "UPDATE chat_image_artifacts SET project_id=?2
         WHERE project_id=?1 AND chat_id=?3 AND session_id IS NULL",
        "UPDATE chat_queued_prompts SET project_id=?2 WHERE project_id=?1 AND chat_id=?3",
    ] {
        transaction.run(owned, [source, target, chat])?;
    }
    transaction.run(
        "UPDATE acp_project_usage SET chat_count = chat_count - 1, revision = revision + 1
         WHERE project_id=?1 AND chat_count > 0",
        [source],
    )?;
    transaction.run(
        "UPDATE acp_project_usage SET chat_count = chat_count + 1, revision = revision + 1
         WHERE project_id=?1",
        [target],
    )?;
    let source_next = first_chat_tab(transaction, source)?;
    transaction.run(
        "UPDATE project_layouts SET active_tab_id=?2, updated_at=?3
         WHERE project_id=?1 AND active_tab_id=?4",
        params![source, source_next, now, chat],
    )?;
    show_chat_tab(transaction, target, chat, now)?;
    if source_is_active {
        transaction.run(
            "UPDATE app_state SET active_project_id=?1, updated_at=?2 WHERE singleton=1",
            params![target, now],
        )?;
    }
    Ok(())
}
