use rusqlite::{Connection, OptionalExtension, params};
use sage_acp_protocol::{
    contract::{ProjectionRevision, SageProjectId, SageRootId},
    file_diff::{DiffRef, SnapshotReadError},
    scheduler::RuntimeOwner,
};

use super::StoreError;

mod session;
pub use session::{
    ChatIntentSnapshotRow, DurableSessionRow, chat_intent_snapshot_row, chat_projection_revision,
    durable_session_row, external_session_capabilities_json, pending_permission_payload_json,
    retry_origin_row, session_binding_and_external, session_capabilities_by_id,
    session_latest_runtime_epoch, session_max_runtime_epoch, session_rewind_meta,
    session_runtime_has_completed_turn,
};

pub fn visible_text_item_payload(
    connection: &Connection,
    project_id: &str,
    turn_id: &str,
    item_id: &str,
) -> Result<Option<String>, StoreError> {
    Ok(connection
        .query_row(
            concat!(
                "SELECT i.payload_json FROM items i
                 WHERE i.project_id=?1 AND i.turn_id=?2 AND i.id=?3 AND i.kind='text' AND ",
                crate::store::turn_undo::visible_turn!("i.session_id", "i.turn_id")
            ),
            params![project_id, turn_id, item_id],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn browser_mcp_session_state_row(
    connection: &Connection,
    owner: &RuntimeOwner,
) -> Result<Option<(String, Option<String>)>, StoreError> {
    Ok(connection
        .query_row(
            "SELECT s.state,e.state FROM agent_sessions s
             LEFT JOIN session_runtime_epochs e ON e.session_id=s.id AND e.runtime_epoch=?4
             WHERE s.project_id=?1 AND s.chat_id=?2 AND s.id=?3",
            params![
                owner.project_id.as_str(),
                owner.chat_id.as_str(),
                owner.session_id.as_str(),
                owner.runtime_epoch.get() as i64
            ],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()?)
}

pub fn current_browser_owner_row(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: Option<&str>,
) -> Result<Option<(String, i64, String)>, StoreError> {
    Ok(connection
        .query_row(
            "SELECT t.id,t.runtime_epoch,s.binding_digest FROM turns t
             JOIN agent_sessions s ON s.id=t.session_id
             JOIN session_runtime_epochs e ON e.session_id=t.session_id AND e.runtime_epoch=t.runtime_epoch
             WHERE t.project_id=?1 AND t.chat_id=?2 AND t.session_id=?3
               AND s.state IN ('ready','active') AND e.state='running'
               AND (?4 IS NULL OR t.id=?4)
               AND t.state NOT IN ('queued','cancelling')
               AND t.state NOT IN ('completed','interrupted','cancelled','failed','deliveryUnknown')
             ORDER BY t.ordinal DESC LIMIT 1",
            params![project_id, chat_id, session_id, turn_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?)
}

pub fn server_request_kind(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: &str,
    runtime_epoch: i64,
    request_id: &str,
) -> Result<Option<String>, StoreError> {
    Ok(connection
        .query_row(
            "SELECT kind FROM server_requests WHERE project_id=?1 AND chat_id=?2 AND session_id=?3
             AND turn_id=?4 AND runtime_epoch=?5 AND id=?6",
            params![
                project_id,
                chat_id,
                session_id,
                turn_id,
                runtime_epoch,
                request_id
            ],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn browser_turn_is_live(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: &str,
    runtime_epoch: i64,
    binding_digest: &str,
) -> Result<bool, StoreError> {
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM turns t JOIN agent_sessions s ON s.id=t.session_id
         JOIN session_runtime_epochs e ON e.session_id=t.session_id AND e.runtime_epoch=t.runtime_epoch
         WHERE t.project_id=?1 AND t.chat_id=?2 AND t.session_id=?3 AND t.id=?4 AND t.runtime_epoch=?5
           AND s.binding_digest=?6 AND s.state IN ('ready','active') AND e.state='running'
           AND t.state NOT IN ('completed','interrupted','cancelled','failed','deliveryUnknown'))",
        params![
            project_id,
            chat_id,
            session_id,
            turn_id,
            runtime_epoch,
            binding_digest
        ],
        |row| row.get(0),
    )?)
}

pub fn session_binding_id_scoped(
    connection: &Connection,
    session_id: &str,
    project_id: &str,
    chat_id: &str,
) -> Result<Option<String>, StoreError> {
    Ok(connection
        .query_row(
            "SELECT binding_id FROM agent_sessions WHERE id=?1 AND project_id=?2 AND chat_id=?3",
            params![session_id, project_id, chat_id],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn verify_diff_snapshot_owner(
    connection: &Connection,
    expected_revision: ProjectionRevision,
    diff_ref: &DiffRef,
) -> Result<(), SnapshotReadError> {
    let current: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM chats c JOIN chat_session_heads h
             ON h.project_id=c.project_id AND h.chat_id=c.id
             WHERE c.project_id=?1 AND c.id=?2 AND h.session_id=?3 AND c.projection_revision=?4)",
            params![
                diff_ref.project_id,
                diff_ref.chat_id,
                diff_ref.session_id,
                expected_revision.get() as i64
            ],
            |row| row.get(0),
        )
        .map_err(|_| SnapshotReadError::Corrupt)?;
    if !current {
        return Err(SnapshotReadError::Stale);
    }
    Ok(())
}

pub fn snapshot_project_roots(
    connection: &Connection,
    project_id: &SageProjectId,
) -> Result<Vec<SageRootId>, SnapshotReadError> {
    let mut statement = connection
        .prepare("SELECT id FROM project_roots WHERE project_id=?1 ORDER BY ordinal,id LIMIT 9")
        .map_err(|_| SnapshotReadError::Corrupt)?;
    let roots = statement
        .query_map([project_id.as_str()], |row| row.get::<_, String>(0))
        .map_err(|_| SnapshotReadError::Corrupt)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| SnapshotReadError::Corrupt)?;
    if roots.is_empty() || roots.len() > 8 {
        return Err(SnapshotReadError::Corrupt);
    }
    roots
        .into_iter()
        .map(|root| SageRootId::parse(root).map_err(|_| SnapshotReadError::Corrupt))
        .collect()
}

pub fn session_has_turns(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
) -> Result<bool, StoreError> {
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM turns WHERE project_id=?1 AND chat_id=?2 AND session_id=?3)",
        params![project_id, chat_id, session_id],
        |row| row.get(0),
    )?)
}

pub fn session_switch_carry_context(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
) -> Result<Option<i64>, StoreError> {
    Ok(connection
        .query_row(
            "SELECT json_extract(payload_json, '$.carryContext')
             FROM session_facts
             WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND kind='sessionHarnessSwitch'
             ORDER BY sequence DESC LIMIT 1",
            params![project_id, chat_id, session_id],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn prior_session_text_items(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    current_session_id: &str,
) -> Result<Vec<(String, String)>, StoreError> {
    let mut statement = connection.prepare(concat!(
        "SELECT i.kind, i.payload_json
         FROM items i
         JOIN agent_sessions s ON s.id = i.session_id
         JOIN turns t ON t.id = i.turn_id
         WHERE i.project_id=?1 AND i.chat_id=?2 AND i.session_id<>?3
           AND i.origin='primary' AND i.kind IN ('text','userPrompt')
           AND i.payload_bytes <= 262144
           AND ",
        crate::store::turn_undo::visible_turn!("i.session_id", "i.turn_id"),
        " ORDER BY s.ordinal DESC, t.ordinal DESC, i.ordinal DESC LIMIT 24"
    ))?;
    let rows = statement
        .query_map(params![project_id, chat_id, current_session_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}
