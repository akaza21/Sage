use rusqlite::{OptionalExtension, params};
use sage_acp_protocol::contract::SageTurnId;
use sage_db::database::Database;

use super::StoreError;

pub(crate) type ChatIntentSnapshotRow = (
    i64,
    i64,
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<i64>,
);

pub struct DurableSessionRow {
    pub binding_id: String,
    pub binding_digest: String,
    pub harness_version: Option<String>,
    pub model_id: Option<String>,
    pub external_session_id: Option<String>,
    pub state: String,
    pub residency: String,
    pub resumed_thread: Option<String>,
}

pub fn chat_intent_snapshot_row(
    database: &Database,
    project_id: &str,
    chat_id: &str,
) -> Result<Option<ChatIntentSnapshotRow>, StoreError> {
    Ok(database
        .read_connection()
        .query_row(
            "SELECT c.projection_revision,c.intent_revision,h.session_id,e.runtime_epoch,t.id,t.state,t.revision
             FROM chats c
             LEFT JOIN chat_session_heads h
               ON h.project_id=c.project_id AND h.chat_id=c.id
             LEFT JOIN session_runtime_epochs e
               ON e.project_id=c.project_id AND e.chat_id=c.id AND e.session_id=h.session_id
              AND e.state IN ('starting','running','terminating')
             LEFT JOIN turns t
               ON t.project_id=c.project_id AND t.chat_id=c.id AND t.session_id=h.session_id
              AND t.state IN ('queued','sending','running','waitingModel','waitingTool',
                              'waitingApproval','waitingUser','cancelling')
             WHERE c.project_id=?1 AND c.id=?2",
            params![project_id, chat_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .optional()?)
}

pub fn external_session_capabilities_json(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
) -> Result<Option<String>, StoreError> {
    Ok(database
        .connection()
        .query_row(
            "SELECT capabilities_json FROM agent_sessions WHERE project_id=?1 AND chat_id=?2 AND id=?3 AND external_session_id IS NOT NULL",
            params![project_id, chat_id, session_id],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn pending_permission_payload_json(
    database: &Database,
    request_id: &str,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: &str,
    runtime_epoch: i64,
) -> Result<Option<String>, StoreError> {
    Ok(database
        .connection()
        .query_row(
            "SELECT normalized_payload_json FROM server_requests WHERE id=?1 AND project_id=?2 AND chat_id=?3 AND session_id=?4 AND turn_id=?5 AND runtime_epoch=?6 AND kind='permission' AND state IN ('received','asked')",
            params![
                request_id,
                project_id,
                chat_id,
                session_id,
                turn_id,
                runtime_epoch
            ],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn chat_projection_revision(
    database: &Database,
    project_id: &str,
    chat_id: &str,
) -> Result<Option<i64>, StoreError> {
    Ok(database
        .connection()
        .query_row(
            "SELECT projection_revision FROM chats WHERE project_id=?1 AND id=?2",
            params![project_id, chat_id],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn durable_session_row(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
) -> Result<Option<DurableSessionRow>, StoreError> {
    Ok(database
        .connection()
        .query_row(
            "SELECT s.binding_id,s.binding_digest,s.harness_version,s.model_id,
                    s.external_session_id,s.state,s.residency,earlier.external_session_id
             FROM agent_sessions s
             LEFT JOIN agent_sessions earlier ON earlier.id=s.resumes_session_id
             WHERE s.project_id=?1 AND s.chat_id=?2 AND s.id=?3",
            params![project_id, chat_id, session_id],
            |row| {
                Ok(DurableSessionRow {
                    binding_id: row.get(0)?,
                    binding_digest: row.get(1)?,
                    harness_version: row.get(2)?,
                    model_id: row.get(3)?,
                    external_session_id: row.get(4)?,
                    state: row.get(5)?,
                    residency: row.get(6)?,
                    resumed_thread: row.get(7)?,
                })
            },
        )
        .optional()?)
}

pub fn session_capabilities_by_id(
    database: &Database,
    session_id: &str,
) -> Result<Option<String>, StoreError> {
    Ok(database
        .connection()
        .query_row(
            "SELECT capabilities_json FROM agent_sessions WHERE id=?1",
            [session_id],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn session_binding_and_external(
    database: &Database,
    session_id: &str,
) -> Result<Option<(String, String)>, StoreError> {
    Ok(database
        .connection()
        .query_row(
            "SELECT binding_id,external_session_id FROM agent_sessions WHERE id=?1",
            [session_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub type ColdRewindPlan = (String, String, Vec<SageTurnId>, i64);

pub fn load_cold_rewind_plan<E>(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    before: &str,
    validate: impl FnOnce(&str) -> Result<(), E>,
) -> Result<Result<ColdRewindPlan, E>, StoreError> {
    let connection = database.connection();
    crate::store::turn_undo::intent::ensure_settled_in(&connection, project_id, chat_id)?;
    let Some((capabilities_json, binding_id, external_session_id)): Option<(
        String,
        String,
        String,
    )> = connection
        .query_row(
            "SELECT capabilities_json, binding_id, external_session_id
                 FROM agent_sessions WHERE project_id=?1 AND chat_id=?2 AND id=?3",
            params![project_id, chat_id, session_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?
    else {
        return Err(StoreError::Conflict {
            resource: "session",
        });
    };
    if let Err(err) = validate(&capabilities_json) {
        return Ok(Err(err));
    }
    let rewind_turns =
        crate::store::rewind::suffix_in(&connection, project_id, chat_id, session_id, before)?;
    let latest_epoch: i64 = connection.query_row(
        "SELECT MAX(e) FROM (
            SELECT COALESCE(MAX(runtime_epoch), 0) AS e FROM turns WHERE session_id=?1
            UNION ALL
            SELECT COALESCE(MAX(runtime_epoch), 0) AS e FROM session_runtime_epochs WHERE session_id=?1
        )",
        [session_id],
        |row| row.get(0),
    )?;
    Ok(Ok((
        binding_id,
        external_session_id,
        rewind_turns,
        latest_epoch,
    )))
}

pub fn session_max_runtime_epoch(database: &Database, session_id: &str) -> Result<i64, StoreError> {
    Ok(database.connection().query_row(
        "SELECT COALESCE(MAX(runtime_epoch),0) FROM session_runtime_epochs WHERE session_id=?1",
        [session_id],
        |row| row.get(0),
    )?)
}

pub fn session_runtime_has_completed_turn(
    database: &Database,
    session_id: &str,
    runtime_epoch: i64,
) -> Result<bool, StoreError> {
    Ok(database.connection().query_row(
        "SELECT EXISTS(SELECT 1 FROM turns WHERE session_id=?1 AND runtime_epoch=?2 AND state='completed')",
        params![session_id, runtime_epoch],
        |row| row.get::<_, i64>(0),
    )? != 0)
}

pub fn retry_origin_row(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    turn_id: &str,
) -> Result<Option<(String, Option<String>)>, StoreError> {
    Ok(database
        .connection()
        .query_row(
            concat!(
                "SELECT t.client_intent_id, i.payload_json
                 FROM turns t LEFT JOIN items i ON i.turn_id=t.id AND i.ordinal=0 AND i.kind='text'
                   AND ",
                crate::store::prompted_turn!("t.session_id", "t.id"),
                " WHERE t.id=?1 AND t.project_id=?2 AND t.chat_id=?3"
            ),
            params![turn_id, project_id, chat_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}
