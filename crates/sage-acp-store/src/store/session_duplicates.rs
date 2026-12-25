use rusqlite::{OptionalExtension, Transaction, params};

use sage_acp_protocol::{contract::SageAgentSessionId, lifecycle::SessionState};

use super::{
    StoreError,
    chat_change::SessionMutation,
    sessions::{ActivateSessionCommand, StartSessionCommand},
    state::StoredName,
};

pub(super) fn start_duplicate(
    transaction: &Transaction<'_>,
    command: &StartSessionCommand,
) -> Result<Option<SessionMutation>, StoreError> {
    let row: Option<(String, bool, String, i64, i64)> = transaction
        .query_row(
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
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?;
    let Some((session, same_start, state, revision, projection)) = row else {
        return Ok(None);
    };
    if !same_start {
        return Err(StoreError::Conflict {
            resource: "clientIntent",
        });
    }
    let session =
        SageAgentSessionId::parse(session).map_err(|_| StoreError::Corrupt("session id"))?;
    let state = SessionState::stored(&state)?;
    SessionMutation::duplicate(session, None, state, revision, projection).map(Some)
}

pub(super) fn activation_duplicate(
    transaction: &Transaction<'_>,
    command: &ActivateSessionCommand,
) -> Result<Option<SessionMutation>, StoreError> {
    let committed_epoch: Option<i64> = transaction
        .query_row(
            "SELECT json_extract(payload_json,'$.runtimeEpoch') FROM session_facts
             WHERE project_id=?1 AND chat_id=?2 AND session_id=?3
               AND kind='sessionActivateIntent'
               AND json_extract(payload_json,'$.clientIntentId')=?4 LIMIT 1",
            params![
                command.project_id.as_str(),
                command.chat_id.as_str(),
                command.session_id.as_str(),
                command.client_intent_id.as_str()
            ],
            |row| row.get(0),
        )
        .optional()?;
    let Some(committed_epoch) = committed_epoch else {
        return Ok(None);
    };
    if committed_epoch != command.runtime_epoch.get() as i64 {
        return Err(StoreError::Conflict {
            resource: "clientIntent",
        });
    }
    let artifact_digest: String = transaction.query_row(
        "SELECT artifact_digest FROM session_runtime_epochs WHERE session_id=?1
         AND runtime_epoch=?2",
        params![
            command.session_id.as_str(),
            command.runtime_epoch.get() as i64
        ],
        |row| row.get(0),
    )?;
    if artifact_digest != command.artifact_digest {
        return Err(StoreError::Conflict {
            resource: "activationArtifact",
        });
    }
    let (state, revision, projection): (String, i64, i64) = transaction.query_row(
        "SELECT state,revision,projection_revision FROM agent_sessions WHERE id=?1",
        [command.session_id.as_str()],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    SessionMutation::duplicate(
        command.session_id.clone(),
        Some(command.runtime_epoch),
        SessionState::stored(&state)?,
        revision,
        projection,
    )
    .map(Some)
}
