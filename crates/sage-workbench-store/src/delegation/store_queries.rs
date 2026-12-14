use rusqlite::{Connection, OptionalExtension, params};
use sage_acp_core::{chat_display_title, redact_prose_hiding_paths};
use sage_acp_protocol::intent::NormalizedPayload;
use sage_acp_store::{TextRole, decode_payload};
use sage_core::{
    error::{AppError, AppResult},
    time::now_millis,
};
use sage_db::{database::Database, error::SqliteResultExt};

use super::{DelegatedSubthreadRead, DelegatedSubthreadSummary, MAX_READ_OUTPUT_BYTES};

pub fn list_delegated_subthreads(
    database: &Database,
    project_id: &str,
    parent_chat_id: Option<&str>,
) -> AppResult<Vec<DelegatedSubthreadSummary>> {
    list_delegated_subthreads_in(&database.connection(), project_id, parent_chat_id)
}

fn list_delegated_subthreads_in(
    connection: &Connection,
    project_id: &str,
    parent_chat_id: Option<&str>,
) -> AppResult<Vec<DelegatedSubthreadSummary>> {
    let sql = if parent_chat_id.is_some() {
        "SELECT d.child_chat_id, d.project_id, d.parent_chat_id, d.root_chat_id,
                c.title, d.role, d.depth,
                COALESCE(h_sess.binding_id, d.requested_binding_id),
                COALESCE(h_sess.model_id, d.requested_model_id),
                d.access_mode, d.workspace_mode, d.lifecycle,
                d.created_at, MAX(d.updated_at, c.updated_at),
                (SELECT COUNT(*) FROM turns t WHERE t.chat_id = d.child_chat_id),
                (SELECT COUNT(DISTINCT w.relative_path) FROM acp_agent_file_writes w JOIN agent_sessions s ON s.id = w.session_id WHERE s.chat_id = d.child_chat_id),
                (SELECT t.state FROM turns t WHERE t.chat_id = d.child_chat_id ORDER BY t.created_at DESC, t.ordinal DESC LIMIT 1),
                EXISTS(SELECT 1 FROM server_requests r WHERE r.chat_id = d.child_chat_id
                       AND r.state IN ('received','asked','allowPending','declinePending'))
         FROM delegated_subthreads d
         JOIN chats c ON c.project_id = d.project_id AND c.id = d.child_chat_id
         LEFT JOIN chat_session_heads h ON h.project_id = d.project_id AND h.chat_id = d.child_chat_id
         LEFT JOIN agent_sessions h_sess ON h_sess.id = h.session_id
         WHERE d.project_id = ?1 AND d.parent_chat_id = ?2
         ORDER BY d.created_at ASC LIMIT 64"
    } else {
        "SELECT d.child_chat_id, d.project_id, d.parent_chat_id, d.root_chat_id,
                c.title, d.role, d.depth,
                COALESCE(h_sess.binding_id, d.requested_binding_id),
                COALESCE(h_sess.model_id, d.requested_model_id),
                d.access_mode, d.workspace_mode, d.lifecycle,
                d.created_at, MAX(d.updated_at, c.updated_at),
                (SELECT COUNT(*) FROM turns t WHERE t.chat_id = d.child_chat_id),
                (SELECT COUNT(DISTINCT w.relative_path) FROM acp_agent_file_writes w JOIN agent_sessions s ON s.id = w.session_id WHERE s.chat_id = d.child_chat_id),
                (SELECT t.state FROM turns t WHERE t.chat_id = d.child_chat_id ORDER BY t.created_at DESC, t.ordinal DESC LIMIT 1),
                EXISTS(SELECT 1 FROM server_requests r WHERE r.chat_id = d.child_chat_id
                       AND r.state IN ('received','asked','allowPending','declinePending'))
         FROM delegated_subthreads d
         JOIN chats c ON c.project_id = d.project_id AND c.id = d.child_chat_id
         LEFT JOIN chat_session_heads h ON h.project_id = d.project_id AND h.chat_id = d.child_chat_id
         LEFT JOIN agent_sessions h_sess ON h_sess.id = h.session_id
         WHERE d.project_id = ?1
         ORDER BY d.created_at ASC LIMIT 128"
    };
    let mut stmt = connection.prepare(sql).db()?;
    let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<DelegatedSubthreadSummary> {
        let stored_title: String = row.get(4)?;
        let lifecycle: String = row.get(11)?;
        let latest_turn_state: Option<String> = row.get(16)?;
        let needs_approval: bool = row.get(17)?;
        let needs_input = latest_turn_state.as_deref() == Some("waitingUser");
        let status = derive_status(
            &lifecycle,
            latest_turn_state.as_deref(),
            needs_approval,
            needs_input,
        );
        Ok(DelegatedSubthreadSummary {
            child_chat_id: row.get(0)?,
            project_id: row.get(1)?,
            parent_chat_id: row.get(2)?,
            root_chat_id: row.get(3)?,
            title: chat_display_title(&stored_title).to_owned(),
            role: row.get(5)?,
            depth: row.get(6)?,
            binding_id: row.get(7)?,
            model_id: row.get(8)?,
            access_mode: row.get(9)?,
            workspace_mode: row.get(10)?,
            status: status.to_owned(),
            turn_count: row.get(14)?,
            changed_files_count: row.get(15)?,
            needs_approval,
            needs_input,
            created_at: row.get(12)?,
            updated_at: row.get(13)?,
        })
    };
    let rows = if let Some(parent) = parent_chat_id {
        stmt.query_map(params![project_id, parent], map_row).db()?
    } else {
        stmt.query_map(params![project_id], map_row).db()?
    };
    rows.collect::<Result<Vec<_>, _>>().db()
}

fn derive_status(
    lifecycle: &str,
    latest_turn_state: Option<&str>,
    needs_approval: bool,
    needs_input: bool,
) -> &'static str {
    if lifecycle == "cancelled" {
        return "cancelled";
    }
    if needs_approval {
        return "needsApproval";
    }
    if needs_input {
        return "needsInput";
    }
    match latest_turn_state {
        Some(
            "queued" | "sending" | "running" | "waitingModel" | "waitingTool" | "waitingApproval"
            | "cancelling",
        ) => "working",
        Some("completed") => "completed",
        Some("failed" | "interrupted" | "deliveryUnknown") => "failed",
        Some("cancelled") => "cancelled",
        None if lifecycle == "failed" => "failed",
        None if lifecycle == "completed" => "completed",
        None => "working",
        _ => "idle",
    }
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

pub fn read_delegated_subthread(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
    child_chat_id: &str,
    artifacts: Vec<String>,
) -> AppResult<DelegatedSubthreadRead> {
    let connection = database.connection();
    let list = list_delegated_subthreads_in(&connection, project_id, Some(parent_chat_id))?;
    let summary = list
        .into_iter()
        .find(|item| item.child_chat_id == child_chat_id)
        .ok_or_else(|| {
            AppError::InvalidRequest("Delegated sub-thread not found for this parent".into())
        })?;

    let latest_payload: Option<String> = connection
        .query_row(
            concat!(
                "SELECT i.payload_json FROM items i
                 JOIN turns t ON t.id = i.turn_id
                 WHERE i.project_id=?1 AND i.chat_id=?2 AND i.origin='primary' AND i.kind='text'
                   AND i.payload_bytes <= 262144
                   AND ",
                sage_acp_store::visible_turn!("i.session_id", "i.turn_id"),
                " ORDER BY t.created_at DESC, t.ordinal DESC, i.ordinal DESC LIMIT 1"
            ),
            params![project_id, child_chat_id],
            |row| row.get(0),
        )
        .optional()
        .db()?;

    let latest_assistant_text = latest_payload.and_then(|json| {
        let (decoded, role) = decode_payload(&json).ok()?;
        match (decoded, role) {
            (NormalizedPayload::Text { text, .. }, None | Some(TextRole::Assistant)) => {
                let raw = text.as_str();
                let mut end = raw.len().min(MAX_READ_OUTPUT_BYTES);
                while end > 0 && !raw.is_char_boundary(end) {
                    end -= 1;
                }
                let clipped = &raw[..end];
                Some(
                    redact_prose_hiding_paths("subthreadRead", clipped, MAX_READ_OUTPUT_BYTES)
                        .unwrap_or_else(|_| clipped.to_owned()),
                )
            }
            _ => None,
        }
    });

    let mut file_stmt = connection
        .prepare(
            "SELECT DISTINCT w.relative_path FROM acp_agent_file_writes w
             JOIN agent_sessions s ON s.id = w.session_id
             WHERE s.project_id=?1 AND s.chat_id=?2 ORDER BY w.relative_path ASC LIMIT 64",
        )
        .db()?;
    let changed_files = file_stmt
        .query_map(params![project_id, child_chat_id], |row| {
            row.get::<_, String>(0)
        })
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()?;

    Ok(DelegatedSubthreadRead {
        summary,
        latest_assistant_text,
        changed_files,
        artifacts,
    })
}

pub fn mark_subthread_lifecycle(
    database: &Database,
    project_id: &str,
    child_chat_id: &str,
    lifecycle: &str,
) -> AppResult<()> {
    database
        .connection()
        .execute(
            "UPDATE delegated_subthreads SET lifecycle=?3, updated_at=?4
             WHERE project_id=?1 AND child_chat_id=?2",
            params![project_id, child_chat_id, lifecycle, now_millis()],
        )
        .db()?;
    Ok(())
}

pub fn active_descendant_chat_ids(
    database: &Database,
    project_id: &str,
    parent_chat_id: &str,
) -> Vec<String> {
    let connection = database.connection();
    let Ok(mut stmt) = connection.prepare(
        "SELECT child_chat_id FROM delegated_subthreads
         WHERE project_id=?1 AND (parent_chat_id=?2 OR root_chat_id=?2) AND lifecycle='active'
         LIMIT 64",
    ) else {
        return Vec::new();
    };
    stmt.query_map(params![project_id, parent_chat_id], |row| {
        row.get::<_, String>(0)
    })
    .ok()
    .map(|rows| rows.flatten().collect())
    .unwrap_or_default()
}
