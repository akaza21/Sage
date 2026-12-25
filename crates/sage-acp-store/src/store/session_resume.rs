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
    StoreError,
    chat_change::{ChatChange, SessionMutation},
    facts::commit,
    session_head::{HeadSession, install_head},
    sessions::valid_digest,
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
    let change = ChatChange::begin_on_view(
        &transaction,
        &command.project_id,
        &command.chat_id,
        command.expected_projection_revision,
        command.now_millis,
    )?;
    let conflict = StoreError::Conflict {
        resource: "resumedSession",
    };
    let parked = parked_head(&transaction, project, chat, earlier)?
        .filter(|parked| parked.has_native_thread)
        .ok_or(conflict)?;
    change.close_idle(&command.earlier_session_id, parked.revision)?;
    let session_id = install_head(
        &change,
        HeadSession {
            binding_id: &parked.binding_id,
            binding_digest: &command.binding_digest,
            harness_version: Some(command.harness_version.as_str()),
            model_id: parked.model_id.as_deref(),
            native: None,
            resumes_session_id: Some(earlier),
        },
    )?;
    // The new session resumes the earlier one's thread, so it keeps that
    // session's confirmed config choices.
    crate::session_config::choices::copy(&transaction, &command.earlier_session_id, &session_id)?;
    let payload = serde_json::json!({"resumesSessionId": earlier});
    change.record(&session_id, "sessionResumeLinked", "committed", payload)?;
    change.publish_quietly()?;
    let linked = change.applied(
        &session_id,
        None,
        SessionState::Created,
        EntityRevision::ZERO,
    );
    commit(transaction)?;
    Ok(linked)
}

/// A Chat's idle head session, with what a session that replaces it takes over.
pub(super) struct ParkedHead {
    pub(super) binding_id: String,
    pub(super) binding_digest: String,
    pub(super) harness_version: Option<String>,
    pub(super) model_id: Option<String>,
    pub(super) revision: i64,
    pub(super) has_native_thread: bool,
}

pub(super) fn parked_head(
    connection: &rusqlite::Connection,
    project: &str,
    chat: &str,
    session: &str,
) -> Result<Option<ParkedHead>, StoreError> {
    Ok(connection
        .query_row(
            "SELECT s.binding_id,s.binding_digest,s.harness_version,s.model_id,s.revision,
                    s.external_session_id IS NOT NULL
             FROM agent_sessions s JOIN chat_session_heads h ON h.session_id=s.id
             WHERE s.project_id=?1 AND s.chat_id=?2 AND s.id=?3
               AND s.state='ready' AND s.residency='cold'
               AND NOT EXISTS(SELECT 1 FROM session_runtime_epochs e WHERE e.session_id=s.id
                 AND e.state IN ('starting','running','terminating'))",
            params![project, chat, session],
            |row| {
                Ok(ParkedHead {
                    binding_id: row.get(0)?,
                    binding_digest: row.get(1)?,
                    harness_version: row.get(2)?,
                    model_id: row.get(3)?,
                    revision: row.get(4)?,
                    has_native_thread: row.get(5)?,
                })
            },
        )
        .optional()?)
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
        let session =
            SageAgentSessionId::parse(id).map_err(|_| StoreError::Corrupt("session id"))?;
        SessionMutation::duplicate(session, None, SessionState::Created, revision, projection)
    })
    .transpose()
}
