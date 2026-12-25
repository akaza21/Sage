use rusqlite::{Connection, Result, Row, params};
use sage_acp_core::chat_display_title;
use sage_core::error::AppResult;
use sage_db::{database::Database, query::Query};

use super::{ChatTurnSnapshot, DelegatedSubthreadSummary, DeliveryState};
use crate::named::Named;

const SUMMARY_SELECT: &str = "SELECT d.*, c.title,
        COALESCE(s.binding_id, d.requested_binding_id) AS binding_id,
        COALESCE(s.model_id, d.requested_model_id) AS model_id,
        s.binding_id IS NOT NULL AS identity_from_session,
        MAX(d.updated_at, c.updated_at) AS changed_at,
        (SELECT COUNT(*) FROM turns t WHERE t.chat_id = d.child_chat_id) AS turn_count,
        (SELECT COUNT(DISTINCT w.relative_path) FROM acp_agent_file_writes w
         JOIN agent_sessions s ON s.id = w.session_id
         WHERE s.chat_id = d.child_chat_id) AS changed_files_count
 FROM delegated_subthreads d
 JOIN chats c ON c.project_id = d.project_id AND c.id = d.child_chat_id
 LEFT JOIN chat_session_heads h ON h.project_id = d.project_id AND h.chat_id = d.child_chat_id
 LEFT JOIN agent_sessions s ON s.id = h.session_id";

fn read_summary(row: &Row<'_>) -> Result<DelegatedSubthreadSummary> {
    let mut summary = DelegatedSubthreadSummary {
        child_chat_id: row.get("child_chat_id")?,
        project_id: row.get("project_id")?,
        parent_chat_id: row.get("parent_chat_id")?,
        root_chat_id: row.get("root_chat_id")?,
        title: chat_display_title(&row.get::<_, String>("title")?).to_owned(),
        role: row.get("role")?,
        depth: row.get("depth")?,
        binding_id: row.get("binding_id")?,
        model_id: row.get("model_id")?,
        requested_effort: row.get("requested_effort")?,
        identity_from_session: row.get("identity_from_session")?,
        access_mode: row.get("access_mode")?,
        workspace_mode: row.get("workspace_mode")?,
        state: row.get::<_, Named<_>>("lifecycle")?.0,
        state_reason: row.get("state_reason")?,
        wait_reason: row.get::<_, Named<_>>("wait_reason")?.0,
        wake_mode: row.get::<_, Named<_>>("wake_mode")?.0,
        turn_count: row.get("turn_count")?,
        changed_files_count: row.get("changed_files_count")?,
        last_progress_at: row.get("last_progress_at")?,
        settle_generation: row.get("settle_generation")?,
        notified_generation: row.get("notified_generation")?,
        acked_generation: row.get("acked_generation")?,
        delivery_state: DeliveryState::None,
        created_at: row.get("created_at")?,
        updated_at: row.get("changed_at")?,
    };
    summary.delivery_state = DeliveryState::of(&summary);
    Ok(summary)
}

pub fn list_delegated_subthreads(
    database: &Database,
    project_id: &str,
    parent_chat_id: Option<&str>,
    active_only: bool,
) -> AppResult<Vec<DelegatedSubthreadSummary>> {
    let (parent, limit) = match parent_chat_id {
        Some(_) => ("d.parent_chat_id = ?2", 64),
        None => ("?2 IS NULL", 128),
    };
    let active = if active_only {
        " AND d.lifecycle IN ('queued','starting','running','waiting')"
    } else {
        ""
    };
    let sql = format!(
        "{SUMMARY_SELECT} WHERE d.project_id = ?1 AND {parent}{active}
         ORDER BY d.created_at ASC LIMIT {limit}"
    );
    let connection = database.connection();
    connection.rows(&sql, params![project_id, parent_chat_id], read_summary)
}

pub fn get_delegated_subthread(
    database: &Database,
    project_id: &str,
    child_chat_id: &str,
) -> AppResult<Option<DelegatedSubthreadSummary>> {
    delegated_subthread_in(&database.connection(), project_id, child_chat_id)
}

pub(super) fn delegated_subthread_in(
    connection: &Connection,
    project_id: &str,
    child_chat_id: &str,
) -> AppResult<Option<DelegatedSubthreadSummary>> {
    connection.maybe(
        &format!("{SUMMARY_SELECT} WHERE d.project_id = ?1 AND d.child_chat_id = ?2"),
        params![project_id, child_chat_id],
        read_summary,
    )
}

pub fn is_delegated_child_or_parent(
    database: &Database,
    project_id: &str,
    chat_id: &str,
) -> AppResult<(bool, bool)> {
    database.connection().one(
        "SELECT EXISTS(SELECT 1 FROM delegated_subthreads WHERE project_id=?1 AND child_chat_id=?2),
                EXISTS(SELECT 1 FROM delegated_subthreads WHERE project_id=?1 AND parent_chat_id=?2)",
        params![project_id, chat_id],
        |row| row.try_into(),
    )
}

pub fn list_non_settled_subthreads(
    database: &Database,
    limit: usize,
) -> AppResult<Vec<(String, String)>> {
    database.connection().rows(
        "SELECT project_id, child_chat_id FROM delegated_subthreads
         WHERE lifecycle IN ('queued','starting','running','waiting')
         ORDER BY updated_at ASC LIMIT ?1",
        [limit.min(64) as i64],
        |row| row.try_into(),
    )
}

pub fn active_delegation_counts(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
) -> AppResult<(i64, i64)> {
    database.connection().one(
        "SELECT COUNT(*) FILTER (WHERE project_id=?1 AND parent_chat_id=?2), COUNT(*)
         FROM delegated_subthreads WHERE lifecycle IN ('queued','starting','running','waiting')",
        params![project_id, parent_chat_id],
        |row| row.try_into(),
    )
}

pub fn chat_turn_snapshot(
    database: &Database,
    project_id: &str,
    chat_id: &str,
) -> AppResult<ChatTurnSnapshot> {
    database.connection().one(
        "SELECT t.id, t.state,
                (SELECT r.kind FROM acp_turn_terminal_reasons r
                 WHERE r.session_id=t.session_id AND r.runtime_epoch=t.runtime_epoch
                   AND r.turn_id=t.id),
                EXISTS(SELECT 1 FROM server_requests
                 WHERE project_id=?1 AND chat_id=?2
                   AND state IN ('received','asked','allowPending','declinePending')),
                EXISTS(SELECT 1 FROM chat_queued_prompts
                 WHERE project_id=?1 AND chat_id=?2 AND prompts_json <> '[]'),
                s.binding_id, s.model_id,
                COALESCE(json_extract(s.capabilities_json, '$.activeTurnSteer'), 0) = 1
         FROM (SELECT 1)
         LEFT JOIN turns t ON t.id = (
           SELECT id FROM turns WHERE project_id=?1 AND chat_id=?2
           ORDER BY created_at DESC, ordinal DESC LIMIT 1)
         LEFT JOIN chat_session_heads h ON h.project_id=?1 AND h.chat_id=?2
         LEFT JOIN agent_sessions s ON s.id = h.session_id",
        params![project_id, chat_id],
        |row| {
            Ok(ChatTurnSnapshot {
                latest_turn_id: row.get(0)?,
                latest_turn_state: row.get(1)?,
                latest_terminal_reason: row.get(2)?,
                has_pending_approval: row.get(3)?,
                queue_non_empty: row.get(4)?,
                session_binding_id: row.get(5)?,
                session_model_id: row.get(6)?,
                active_turn_steer: row.get(7)?,
            })
        },
    )
}
