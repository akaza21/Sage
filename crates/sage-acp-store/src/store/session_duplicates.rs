use rusqlite::{Transaction, params};

use sage_acp_protocol::{contract::SageAgentSessionId, lifecycle::SessionState};

use super::{
    StoreError,
    chat_change::{SessionMutation, StoredSession, committed_epoch},
    rows::Rows,
    sessions::{ActivateSessionCommand, StartSessionCommand},
    state::StoredName,
    store_error::require,
};

pub(super) fn start_duplicate(
    transaction: &Transaction<'_>,
    command: &StartSessionCommand,
) -> Result<Option<SessionMutation>, StoreError> {
    let row: Option<(String, bool, String, i64, i64)> = transaction.maybe(
        "SELECT s.id,s.binding_id=?4 AND s.binding_digest=?5 AND s.harness_version IS ?6
                    AND s.model_id IS ?7,s.state,s.revision,s.projection_revision
             FROM session_facts f JOIN agent_sessions s ON s.id=f.session_id
             WHERE f.project_id=?1 AND f.chat_id=?2 AND f.kind='sessionStartIntent'
               AND json_extract(f.payload_json,'$.clientIntentId')=?3 LIMIT 1",
        params![
            command.project_id.as_str(),
            command.chat_id.as_str(),
            command.client_intent_id.as_str(),
            command.binding_id.as_str(),
            command.binding_digest,
            command.harness_version.as_ref().map(|value| value.as_str()),
            command.model_id.as_ref().map(|value| value.as_str())
        ],
    )?;
    let Some((session, same_start, state, revision, projection)) = row else {
        return Ok(None);
    };
    require(same_start, "clientIntent")?;
    let session =
        SageAgentSessionId::parse(session).map_err(|_| StoreError::Corrupt("session id"))?;
    let state = SessionState::stored(&state)?;
    SessionMutation::duplicate(session, None, state, revision, projection).map(Some)
}

pub(super) fn activation_duplicate(
    transaction: &Transaction<'_>,
    command: &ActivateSessionCommand,
) -> Result<Option<SessionMutation>, StoreError> {
    let committed_epoch = committed_epoch(
        transaction,
        &command.owner,
        "sessionActivateIntent",
        &command.client_intent_id,
    )?;
    let Some(committed_epoch) = committed_epoch else {
        return Ok(None);
    };
    require(
        committed_epoch == command.owner.runtime_epoch.get() as i64,
        "clientIntent",
    )?;
    let artifact_digest: String = transaction.one(
        "SELECT artifact_digest FROM session_runtime_epochs WHERE session_id=?1
         AND runtime_epoch=?2",
        params![
            command.owner.session_id.as_str(),
            command.owner.runtime_epoch.get() as i64
        ],
    )?;
    require(
        artifact_digest == command.artifact_digest,
        "activationArtifact",
    )?;
    StoredSession::load(transaction, &command.owner)?
        .duplicate(&command.owner)
        .map(Some)
}
