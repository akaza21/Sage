//! Continues a Chat whose head session was bound by an earlier harness
//! release. A Chat holds one live session, so the parked earlier session is
//! closed; its identity and everything recorded under it stay as they are.
//! A new head session on the current binding links to it, and its first
//! activation resumes the linked native thread.

use rusqlite::{OptionalExtension, params};
use sage_db::database::Database;

use sage_acp_protocol::{
    contract::{
        EntityRevision, ProjectionRevision, SafeText, SageAgentSessionId, SageChatId, SageProjectId,
    },
    lifecycle::SessionState,
};

use super::{
    MutationDisposition, StoreError,
    facts::{
        append_fact_payload, entity_revision_from_i64, next_projection_revision,
        projection_from_i64,
    },
    session_head::{HeadSession, install_head_session},
    sessions::{
        PENDING_CAPABILITIES_JSON, SessionMutation, ensure_one, ensure_session_capacity,
        update_chat_projection, valid_digest, validate_chat_revision,
    },
    terminal::append_entity_fact,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeEarlierSessionCommand {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub expected_projection_revision: ProjectionRevision,
    pub earlier_session_id: SageAgentSessionId,
    pub binding_digest: String,
    pub harness_version: SafeText<128>,
    pub now_millis: i64,
}

/// Installs a `created` head session on the current binding that resumes
/// the earlier head's native thread. Repeating it while that session is
/// still `created` returns it as a duplicate; once it has started, the
/// earlier session is no longer the head and a repeat is a conflict.
pub fn link_resumed_session(
    database: &Database,
    command: ResumeEarlierSessionCommand,
) -> Result<SessionMutation, StoreError> {
    if !valid_digest(&command.binding_digest) {
        return Err(StoreError::Corrupt("binding digest"));
    }
    let project = command.project_id.as_str();
    let chat = command.chat_id.as_str();
    let earlier = command.earlier_session_id.as_str();
    let mut connection = database
        .write_connection()
        .map_err(|_| StoreError::Conflict {
            resource: "session",
        })?;
    let transaction = connection.transaction()?;
    if let Some(linked) = unstarted_continuation(&transaction, project, chat, earlier)? {
        return Ok(linked);
    }
    validate_chat_revision(
        &transaction,
        &command.project_id,
        &command.chat_id,
        command.expected_projection_revision,
    )?;
    let (binding_id, model_id, revision): (String, Option<String>, i64) = transaction
        .query_row(
            "SELECT s.binding_id,s.model_id,s.revision FROM agent_sessions s
             JOIN chat_session_heads h ON h.session_id=s.id
             WHERE s.project_id=?1 AND s.chat_id=?2 AND s.id=?3
               AND s.state='ready' AND s.residency='cold'
               AND s.external_session_id IS NOT NULL",
            params![project, chat, earlier],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?
        .ok_or(StoreError::Conflict {
            resource: "resumedSession",
        })?;
    if transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM session_runtime_epochs WHERE session_id=?1
           AND state IN ('starting','running','terminating'))",
        [earlier],
        |row| row.get::<_, bool>(0),
    )? {
        return Err(StoreError::Conflict {
            resource: "resumedSession",
        });
    }
    ensure_session_capacity(&transaction, &command.project_id, &command.chat_id)?;
    let ordinal: i64 = transaction.query_row(
        "SELECT MAX(ordinal)+1 FROM agent_sessions WHERE chat_id=?1",
        [chat],
        |row| row.get(0),
    )?;
    let projection = next_projection_revision(&transaction, project, chat)?;
    close_parked(
        &transaction,
        ParkedSession {
            project_id: &command.project_id,
            chat_id: &command.chat_id,
            session_id: &command.earlier_session_id,
            revision: entity_revision_from_i64(revision)?,
        },
        projection,
        command.now_millis,
    )?;
    let session_id = install_head_session(
        &transaction,
        HeadSession {
            project,
            chat,
            ordinal,
            binding_id: &binding_id,
            binding_digest: &command.binding_digest,
            harness_version: Some(command.harness_version.as_str()),
            model_id: model_id.as_deref(),
            external_session_id: None,
            resumes_session_id: Some(earlier),
            capabilities_json: PENDING_CAPABILITIES_JSON,
            state: "created",
        },
        projection,
        command.now_millis,
    )?;
    // The new session resumes the earlier one's thread, so it keeps that
    // session's confirmed config choices.
    crate::session_config::choices::copy(&transaction, &command.earlier_session_id, &session_id)?;
    let payload = serde_json::json!({
        "kind": "sessionResumeLinked",
        "entityId": session_id.as_str(),
        "state": "committed",
        "resumesSessionId": earlier,
    })
    .to_string();
    append_fact_payload(
        &transaction,
        project,
        chat,
        session_id.as_str(),
        None,
        "sessionResumeLinked",
        &payload,
        projection,
        command.now_millis,
    )?;
    update_chat_projection(
        &transaction,
        &command.project_id,
        &command.chat_id,
        projection,
    )?;
    transaction
        .commit()
        .map_err(|_| StoreError::CommitUnknown)?;
    Ok(SessionMutation {
        session_id,
        runtime_epoch: None,
        state: SessionState::Created,
        revision: EntityRevision::ZERO,
        projection_revision: projection,
        disposition: MutationDisposition::Applied,
    })
}

pub(super) struct ParkedSession<'a> {
    pub(super) project_id: &'a SageProjectId,
    pub(super) chat_id: &'a SageChatId,
    pub(super) session_id: &'a SageAgentSessionId,
    pub(super) revision: EntityRevision,
}

/// Closes the parked earlier session: its head is removed first, then it
/// moves through `closing` to `closed`. Nothing else about it changes.
pub(super) fn close_parked(
    transaction: &rusqlite::Transaction<'_>,
    parked: ParkedSession<'_>,
    projection: ProjectionRevision,
    now_millis: i64,
) -> Result<(), StoreError> {
    let earlier = parked.session_id.as_str();
    let revision = parked.revision;
    let next = revision.next().map_err(|_| StoreError::CounterExhausted)?;
    ensure_one(
        transaction.execute(
            "DELETE FROM chat_session_heads WHERE session_id=?1",
            [earlier],
        )?,
        "chat head",
    )?;
    ensure_one(
        transaction.execute(
            "UPDATE agent_sessions SET state='closing' WHERE id=?1 AND state='ready'",
            [earlier],
        )?,
        "session",
    )?;
    ensure_one(
        transaction.execute(
            "UPDATE agent_sessions SET state='closed',revision=?2,projection_revision=?3,
             updated_at=?4,terminal_at=?4 WHERE id=?1 AND state='closing'",
            params![
                earlier,
                next.get() as i64,
                projection.get() as i64,
                now_millis
            ],
        )?,
        "session",
    )?;
    append_entity_fact(
        transaction,
        parked.project_id,
        parked.chat_id,
        parked.session_id,
        None,
        "sessionTerminal",
        earlier,
        "closed",
        projection,
        now_millis,
    )
}

/// The Chat's head when it already continues the closed `earlier` session,
/// by resuming its thread or by restarting it after an undo, and has not
/// started.
pub fn unstarted_continuation(
    connection: &rusqlite::Connection,
    project: &str,
    chat: &str,
    earlier: &str,
) -> Result<Option<SessionMutation>, StoreError> {
    let row: Option<(String, i64, i64)> = connection
        .query_row(
            "SELECT s.id,s.revision,c.projection_revision FROM agent_sessions s
             JOIN chat_session_heads h ON h.session_id=s.id
             JOIN chats c ON c.project_id=s.project_id AND c.id=s.chat_id
             WHERE s.project_id=?1 AND s.chat_id=?2 AND s.state='created'
               AND (s.resumes_session_id=?3 OR EXISTS(SELECT 1 FROM session_facts f
                 WHERE f.session_id=s.id AND f.kind='sessionRestarted'
                   AND json_extract(f.payload_json,'$.replacesSessionId')=?3))",
            params![project, chat, earlier],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    row.map(|(id, revision, projection)| {
        Ok(SessionMutation {
            session_id: SageAgentSessionId::parse(id)
                .map_err(|_| StoreError::Corrupt("session id"))?,
            runtime_epoch: None,
            state: SessionState::Created,
            revision: entity_revision_from_i64(revision)?,
            projection_revision: projection_from_i64(projection)?,
            disposition: MutationDisposition::Duplicate,
        })
    })
    .transpose()
}
