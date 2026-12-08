use rusqlite::{OptionalExtension, params};
use sage_acp_protocol::{
    contract::{ProjectionRevision, SageProjectId, SageRootId},
    file_diff::{DiffRef, SnapshotData, SnapshotReadError},
    scheduler::RuntimeOwner,
};
use sage_db::database::Database;

use super::StoreError;
use crate::{ChildTranscriptScope, ChildTranscriptStoreError};

pub(crate) mod session;

pub fn visible_text_item_payload(
    database: &Database,
    project_id: &str,
    turn_id: &str,
    item_id: &str,
) -> Result<Option<String>, StoreError> {
    Ok(database
        .connection()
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
    database: &Database,
    owner: &RuntimeOwner,
) -> Result<Option<(String, Option<String>)>, StoreError> {
    let conn = database.read_connection();
    let mut stmt = conn.prepare_cached(
        "SELECT s.state,e.state FROM agent_sessions s
         LEFT JOIN session_runtime_epochs e ON e.session_id=s.id AND e.runtime_epoch=?4
         WHERE s.project_id=?1 AND s.chat_id=?2 AND s.id=?3",
    )?;
    Ok(stmt
        .query_row(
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
    database: &Database,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: Option<&str>,
) -> Result<Option<(String, i64, String)>, StoreError> {
    Ok(database
        .connection()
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
    database: &Database,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: &str,
    runtime_epoch: i64,
    request_id: &str,
) -> Result<Option<String>, StoreError> {
    Ok(database
        .connection()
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
    database: &Database,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: &str,
    runtime_epoch: i64,
    binding_digest: &str,
) -> Result<bool, StoreError> {
    Ok(database.connection().query_row(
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

pub fn probe_child_transcript(
    database: &Database,
    scope: &ChildTranscriptScope,
) -> Result<(Option<String>, Option<String>, bool), ChildTranscriptStoreError> {
    let connection = database.connection();
    let row: Option<(String, String)> = connection
        .query_row(
            "SELECT capabilities_json, binding_id FROM agent_sessions WHERE id=?1 AND project_id=?2 AND chat_id=?3",
            params![
                scope.owner.session_id.as_str(),
                scope.owner.project_id.as_str(),
                scope.owner.chat_id.as_str()
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|e| ChildTranscriptStoreError::Projection(e.into()))?;
    let running = match crate::verify_current_binding(&connection, scope) {
        Ok(()) => true,
        Err(ChildTranscriptStoreError::Stale) => false,
        Err(error) => return Err(error),
    };
    let (capabilities_json, binding_id) = row.unzip();
    Ok((capabilities_json, binding_id, running))
}

pub fn read_file_snapshot(
    database: &Database,
    project_id: &SageProjectId,
    expected_revision: ProjectionRevision,
    diff_ref: &DiffRef,
    roots: Option<&[SageRootId]>,
) -> Result<SnapshotData, SnapshotReadError> {
    let corrupt = |_| SnapshotReadError::Corrupt;
    let connection = database.connection();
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
        .map_err(corrupt)?;
    if !current {
        return Err(SnapshotReadError::Stale);
    }
    if let Some(roots) = roots {
        return crate::read_snapshot(&connection, diff_ref, roots);
    }
    let mut statement = connection
        .prepare("SELECT id FROM project_roots WHERE project_id=?1 ORDER BY ordinal,id LIMIT 9")
        .map_err(corrupt)?;
    let loaded = statement
        .query_map([project_id.as_str()], |row| row.get::<_, String>(0))
        .map_err(corrupt)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(corrupt)?;
    if loaded.is_empty() || loaded.len() > 8 {
        return Err(SnapshotReadError::Corrupt);
    }
    let parsed = loaded
        .into_iter()
        .map(|root| SageRootId::parse(root).map_err(|_| SnapshotReadError::Corrupt))
        .collect::<Result<Vec<_>, _>>()?;
    crate::read_snapshot(&connection, diff_ref, &parsed)
}

pub fn load_handoff_text_items(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
) -> Result<Option<Vec<(String, String)>>, StoreError> {
    let connection = database.connection();
    let has_turns: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE project_id=?1 AND chat_id=?2 AND session_id=?3)",
            params![project_id, chat_id, session_id],
            |row| row.get(0),
        )
        .unwrap_or(true);
    let carry: Option<i64> = connection
        .query_row(
            "SELECT json_extract(payload_json, '$.carryContext')
             FROM session_facts
             WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND kind='sessionHarnessSwitch'
             ORDER BY sequence DESC LIMIT 1",
            params![project_id, chat_id, session_id],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten();
    if has_turns || carry != Some(1) {
        return Ok(None);
    }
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
        .query_map(params![project_id, chat_id, session_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(rows))
}
