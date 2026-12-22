use rusqlite::{Connection, OptionalExtension, Row, params};
use sage_acp_core::chat_display_title;
use sage_core::error::AppResult;
use sage_db::{database::Database, error::SqliteResultExt};

use super::{
    ChatTurnSnapshot, DelegatedSubthreadSummary, DeliveryState, SubthreadState, WaitReason,
    WakeMode,
};

const SUMMARY_SELECT: &str =
    "SELECT d.child_chat_id, d.project_id, d.parent_chat_id, d.root_chat_id,
        c.title, d.role, d.depth,
        h_sess.binding_id, d.requested_binding_id,
        h_sess.model_id, d.requested_model_id,
        d.requested_effort, d.access_mode, d.workspace_mode,
        d.lifecycle, d.state_reason, d.wait_reason, d.wake_mode,
        d.settle_generation, d.notified_generation, d.acked_generation,
        d.last_progress_at, d.created_at, MAX(d.updated_at, c.updated_at),
        (SELECT COUNT(*) FROM turns t WHERE t.chat_id = d.child_chat_id),
        (SELECT COUNT(DISTINCT w.relative_path) FROM acp_agent_file_writes w
         JOIN agent_sessions s ON s.id = w.session_id WHERE s.chat_id = d.child_chat_id)
 FROM delegated_subthreads d
 JOIN chats c ON c.project_id = d.project_id AND c.id = d.child_chat_id
 LEFT JOIN chat_session_heads h ON h.project_id = d.project_id AND h.chat_id = d.child_chat_id
 LEFT JOIN agent_sessions h_sess ON h_sess.id = h.session_id";

fn map_summary_row(row: &Row<'_>) -> rusqlite::Result<DelegatedSubthreadSummary> {
    let stored_title: String = row.get(4)?;
    let sess_binding: Option<String> = row.get(7)?;
    let req_binding: Option<String> = row.get(8)?;
    let sess_model: Option<String> = row.get(9)?;
    let req_model: Option<String> = row.get(10)?;
    let identity_from_session = sess_binding.is_some();
    let lifecycle_raw: String = row.get(14)?;
    let state = SubthreadState::parse(&lifecycle_raw).unwrap_or(SubthreadState::Failed);
    let wait_reason_raw: Option<String> = row.get(16)?;
    let wait_reason = wait_reason_raw.as_deref().and_then(WaitReason::parse);
    let wake_mode_raw: String = row.get(17)?;
    let wake_mode = WakeMode::parse(&wake_mode_raw).unwrap_or(WakeMode::Always);
    let settle_generation: i64 = row.get(18)?;
    let notified_generation: i64 = row.get(19)?;
    let acked_generation: i64 = row.get(20)?;
    let delivery_state = DeliveryState::derive(
        state,
        wake_mode,
        settle_generation,
        notified_generation,
        acked_generation,
    );
    Ok(DelegatedSubthreadSummary {
        child_chat_id: row.get(0)?,
        project_id: row.get(1)?,
        parent_chat_id: row.get(2)?,
        root_chat_id: row.get(3)?,
        title: chat_display_title(&stored_title).to_owned(),
        role: row.get(5)?,
        depth: row.get(6)?,
        binding_id: sess_binding.or(req_binding),
        model_id: sess_model.or(req_model),
        requested_effort: row.get(11)?,
        identity_from_session,
        access_mode: row.get(12)?,
        workspace_mode: row.get(13)?,
        state,
        state_reason: row.get(15)?,
        wait_reason,
        wake_mode,
        turn_count: row.get(24)?,
        changed_files_count: row.get(25)?,
        last_progress_at: row.get(21)?,
        settle_generation,
        notified_generation,
        acked_generation,
        delivery_state,
        created_at: row.get(22)?,
        updated_at: row.get(23)?,
    })
}

pub fn list_delegated_subthreads(
    database: &Database,
    project_id: &str,
    parent_chat_id: Option<&str>,
    active_only: bool,
) -> AppResult<Vec<DelegatedSubthreadSummary>> {
    list_delegated_subthreads_in(
        &database.connection(),
        project_id,
        parent_chat_id,
        active_only,
    )
}

pub(crate) fn list_delegated_subthreads_in(
    connection: &Connection,
    project_id: &str,
    parent_chat_id: Option<&str>,
    active_only: bool,
) -> AppResult<Vec<DelegatedSubthreadSummary>> {
    let active = "d.lifecycle IN ('queued','starting','running','waiting')";
    let active_clause = if active_only {
        format!(" AND {active}")
    } else {
        String::new()
    };
    let (parent_clause, limit) = if parent_chat_id.is_some() {
        (" AND d.parent_chat_id = ?2", 64)
    } else {
        ("", 128)
    };
    let sql = format!(
        "{SUMMARY_SELECT} WHERE d.project_id = ?1{parent_clause}{active_clause}
         ORDER BY {active} DESC, d.created_at DESC, d.rowid DESC LIMIT {limit}"
    );
    let mut stmt = connection.prepare(&sql).db()?;
    let rows = if let Some(parent) = parent_chat_id {
        stmt.query_map(params![project_id, parent], map_summary_row)
            .db()?
    } else {
        stmt.query_map(params![project_id], map_summary_row).db()?
    };
    let mut summaries = rows.collect::<Result<Vec<_>, _>>().db()?;
    summaries.reverse();
    summaries.sort_by_key(|summary| summary.created_at);
    Ok(summaries)
}

pub fn get_delegated_subthread(
    database: &Database,
    project_id: &str,
    child_chat_id: &str,
) -> AppResult<Option<DelegatedSubthreadSummary>> {
    let sql = format!("{SUMMARY_SELECT} WHERE d.project_id = ?1 AND d.child_chat_id = ?2 LIMIT 1");
    database
        .connection()
        .query_row(&sql, params![project_id, child_chat_id], map_summary_row)
        .optional()
        .db()
}

pub fn verify_parent_owns_child(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
    child_chat_id: &str,
) -> AppResult<bool> {
    database
        .connection()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM delegated_subthreads
             WHERE project_id=?1 AND parent_chat_id=?2 AND child_chat_id=?3)",
            params![project_id, parent_chat_id, child_chat_id],
            |row| row.get(0),
        )
        .db()
}

pub fn active_descendant_chat_ids(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
) -> AppResult<Vec<String>> {
    let connection = database.connection();
    let mut stmt = connection
        .prepare(
            "SELECT child_chat_id FROM delegated_subthreads
             WHERE project_id=?1 AND (parent_chat_id=?2 OR root_chat_id=?2)
               AND lifecycle IN ('queued','starting','running','waiting')
             LIMIT 64",
        )
        .db()?;
    let rows = stmt
        .query_map(params![project_id, parent_chat_id], |row| {
            row.get::<_, String>(0)
        })
        .db()?;
    rows.collect::<Result<Vec<_>, _>>().db()
}

pub fn is_delegated_child_or_parent(
    database: &Database,
    project_id: &str,
    chat_id: &str,
) -> AppResult<(bool, bool)> {
    let connection = database.connection();
    let is_child: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM delegated_subthreads
             WHERE project_id=?1 AND child_chat_id=?2)",
            params![project_id, chat_id],
            |row| row.get(0),
        )
        .db()?;
    let is_parent: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM delegated_subthreads
             WHERE project_id=?1 AND parent_chat_id=?2)",
            params![project_id, chat_id],
            |row| row.get(0),
        )
        .db()?;
    Ok((is_child, is_parent))
}

pub fn list_non_settled_subthreads(
    database: &Database,
    limit: usize,
) -> AppResult<Vec<(String, String)>> {
    let connection = database.connection();
    let mut stmt = connection
        .prepare(
            "SELECT project_id, child_chat_id FROM delegated_subthreads
             WHERE lifecycle IN ('queued','starting','running','waiting')
             ORDER BY updated_at ASC LIMIT ?1",
        )
        .db()?;
    let rows = stmt
        .query_map([limit.min(64) as i64], |row| Ok((row.get(0)?, row.get(1)?)))
        .db()?;
    rows.collect::<Result<Vec<_>, _>>().db()
}

pub fn active_delegation_counts(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
) -> AppResult<(i64, i64)> {
    let connection = database.connection();
    let for_parent: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM delegated_subthreads
             WHERE project_id=?1 AND parent_chat_id=?2
               AND lifecycle IN ('queued','starting','running','waiting')",
            params![project_id, parent_chat_id],
            |row| row.get(0),
        )
        .db()?;
    let global: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM delegated_subthreads
             WHERE lifecycle IN ('queued','starting','running','waiting')",
            [],
            |row| row.get(0),
        )
        .db()?;
    Ok((for_parent, global))
}

pub fn chat_turn_snapshot(
    database: &Database,
    project_id: &str,
    chat_id: &str,
) -> AppResult<ChatTurnSnapshot> {
    let connection = database.connection();
    let latest: Option<(String, String, String, i64)> = connection
        .query_row(
            "SELECT id, state, session_id, runtime_epoch FROM turns
             WHERE project_id=?1 AND chat_id=?2
             ORDER BY created_at DESC, ordinal DESC LIMIT 1",
            params![project_id, chat_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .db()?;
    let latest_terminal_reason = if let Some((turn_id, _, session_id, epoch)) = &latest {
        connection
            .query_row(
                "SELECT kind FROM acp_turn_terminal_reasons
                 WHERE session_id=?1 AND runtime_epoch=?2 AND turn_id=?3",
                params![session_id, epoch, turn_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .db()?
    } else {
        None
    };
    let has_pending_approval: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM server_requests
             WHERE project_id=?1 AND chat_id=?2
               AND state IN ('received','asked','allowPending','declinePending'))",
            params![project_id, chat_id],
            |row| row.get(0),
        )
        .db()?;
    let queue_non_empty: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_queued_prompts
             WHERE project_id=?1 AND chat_id=?2 AND prompts_json <> '[]')",
            params![project_id, chat_id],
            |row| row.get(0),
        )
        .db()?;
    let session: Option<(String, Option<String>, String)> = connection
        .query_row(
            "SELECT s.binding_id, s.model_id, s.capabilities_json
             FROM chat_session_heads h
             JOIN agent_sessions s ON s.id = h.session_id
             WHERE h.project_id=?1 AND h.chat_id=?2",
            params![project_id, chat_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .db()?;
    let (session_binding_id, session_model_id, active_turn_steer) = match session {
        Some((binding_id, model_id, caps_json)) => {
            let steer = serde_json::from_str::<serde_json::Value>(&caps_json)
                .ok()
                .and_then(|v| v.get("activeTurnSteer")?.as_bool())
                .unwrap_or(false);
            (Some(binding_id), model_id, steer)
        }
        None => (None, None, false),
    };
    Ok(ChatTurnSnapshot {
        latest_turn_id: latest.as_ref().map(|t| t.0.clone()),
        latest_turn_state: latest.map(|t| t.1),
        latest_terminal_reason,
        has_pending_approval,
        queue_non_empty,
        session_binding_id,
        session_model_id,
        active_turn_steer,
    })
}
