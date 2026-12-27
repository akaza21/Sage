//! Continues a Chat whose head session was bound by an earlier harness
//! release. A Chat holds one live session, so the parked earlier session is
//! closed; its identity and everything recorded under it stay as they are.
//! A new head session on the current binding links to it, and its first
//! activation resumes the linked native thread.

use rusqlite::params;
use sage_db::database::Database;

use sage_acp_protocol::{
    contract::{ProjectionRevision, SafeText, SageAgentSessionId, SageChatId, SageProjectId},
    lifecycle::SessionState,
};

use super::{
    StoreError,
    chat_change::{ChatChange, SessionMutation},
    facts::commit,
    rows::{Rows, row},
    session_head::{HeadSession, install_head},
    sessions::valid_digest,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaceParkedSessionCommand {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub expected_projection_revision: ProjectionRevision,
    pub session_id: SageAgentSessionId,
    /// The installed copy of the agent, which the replacing session runs on.
    pub binding_digest: String,
    pub harness_version: Option<SafeText<128>>,
    pub now_millis: i64,
}

/// Installs a `created` head session on the current binding that resumes
/// the earlier head's native thread. Repeating it while that session is
/// still `created` returns it as a duplicate; once it has started, the
/// earlier session is no longer the head and a repeat is a conflict.
pub fn link_resumed_session(
    database: &Database,
    command: ReplaceParkedSessionCommand,
) -> Result<SessionMutation, StoreError> {
    let project = command.project_id.as_str();
    let chat = command.chat_id.as_str();
    let earlier = command.session_id.as_str();
    let mut connection = database
        .write_connection()
        .map_err(|_| StoreError::Conflict("session"))?;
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
    const CONFLICT: StoreError = StoreError::Conflict("resumedSession");
    let parked = parked_head(&transaction, project, chat, earlier)?.ok_or(CONFLICT)?;
    let resumed = if parked.is_bound {
        earlier
    } else {
        parked.resumes_session_id.as_deref().ok_or(CONFLICT)?
    };
    let payload = serde_json::json!({"resumesSessionId": resumed});
    let session_id = replace_parked(
        &change,
        (&command, &parked),
        Some(resumed),
        ("sessionResumeLinked", payload),
    )?;
    change.publish_quietly()?;
    let linked = change.created(&session_id);
    commit(transaction)?;
    Ok(linked)
}

row! {
    /// A Chat's idle head session, with what a session that replaces it takes over.
    /// It `is_bound` to a native thread of its own once it has started.
    pub(super) struct ParkedHead {
        pub(super) binding_id: String,
        pub(super) model_id: Option<String>,
        pub(super) revision: i64,
        pub(super) is_bound: bool,
        pub(super) resumes_session_id: Option<String>,
    }
}

pub(super) fn parked_head(
    connection: &rusqlite::Connection,
    project: &str,
    chat: &str,
    session: &str,
) -> Result<Option<ParkedHead>, StoreError> {
    Ok(connection.maybe(
        "SELECT s.binding_id,s.model_id,s.revision,s.external_session_id IS NOT NULL,
                s.resumes_session_id
         FROM agent_sessions s JOIN chat_session_heads h ON h.session_id=s.id
         WHERE s.project_id=?1 AND s.chat_id=?2 AND s.id=?3
           AND s.state IN ('ready','created') AND s.residency='cold'
           AND NOT EXISTS(SELECT 1 FROM session_runtime_epochs e WHERE e.session_id=s.id
             AND e.state IN ('starting','running','terminating'))",
        params![project, chat, session],
    )?)
}

/// Closes the parked head and installs a session of the same agent, which
/// keeps its confirmed config choices and records why it took its place.
pub(super) fn replace_parked(
    change: &ChatChange<'_>,
    (command, parked): (&ReplaceParkedSessionCommand, &ParkedHead),
    resumes_session_id: Option<&str>,
    (fact, payload): (&str, serde_json::Value),
) -> Result<SageAgentSessionId, StoreError> {
    if !valid_digest(&command.binding_digest) {
        return Err(StoreError::Corrupt("binding digest"));
    }
    change.close_idle(&command.session_id, parked.revision)?;
    let session = install_head(
        change,
        HeadSession {
            binding_id: &parked.binding_id,
            binding_digest: &command.binding_digest,
            harness_version: command.harness_version.as_ref().map(|v| v.as_str()),
            model_id: parked.model_id.as_deref(),
            native: None,
            resumes_session_id,
        },
    )?;
    crate::session_config::choices::copy(change.transaction, &command.session_id, &session)?;
    change.record(&session, fact, "committed", payload)?;
    Ok(session)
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
    let row: Option<(String, i64, i64)> = connection.maybe(
        "SELECT s.id,s.revision,c.projection_revision FROM agent_sessions s
             JOIN chat_session_heads h ON h.session_id=s.id
             JOIN chats c ON c.project_id=s.project_id AND c.id=s.chat_id
             WHERE s.project_id=?1 AND s.chat_id=?2 AND s.state='created'
               AND (s.resumes_session_id=?3 OR EXISTS(SELECT 1 FROM session_facts f
                 WHERE f.session_id=s.id AND f.kind='sessionRestarted'
                   AND json_extract(f.payload_json,'$.replacesSessionId')=?3))",
        params![project, chat, earlier],
    )?;
    row.map(|(id, revision, projection)| {
        let session =
            SageAgentSessionId::parse(id).map_err(|_| StoreError::Corrupt("session id"))?;
        SessionMutation::duplicate(session, None, SessionState::Created, revision, projection)
    })
    .transpose()
}
