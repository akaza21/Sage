use rusqlite::{OptionalExtension, params};

use sage_acp_protocol::{
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId},
    intent::{CapabilitySnapshotV1, ExternalId},
    lifecycle::{Residency, SessionState},
};
use sage_core::limits::LIMITS;

use super::{
    StoreError,
    chat_change::{ChatChange, SessionMutation},
    facts::{commit, entity_revision_from_i64},
    session_head::PENDING_CAPABILITIES_JSON,
    sessions::valid_digest,
    state::{parse_session_state, session_state_text},
    store_error::ensure_one,
};

pub(crate) mod abort;
pub(crate) use abort::{AbortActivationCommand, abort_activation};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompleteActivationCommand {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
    pub binding_digest: String,
    pub artifact_digest: String,
    pub external_session_id: ExternalId,
    pub capabilities_json: String,
    pub now_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailActivationCommand {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
    pub binding_digest: String,
    pub artifact_digest: String,
    pub terminal: SessionState,
    pub exit_kind: RequiredText<128>,
    pub now_millis: i64,
}

struct ActivationRow {
    session_state: String,
    external_session_id: Option<String>,
    capabilities_json: String,
    session_revision: i64,
    projection_revision: i64,
    binding_digest: String,
    epoch_state: String,
    artifact_digest: Option<String>,
    exit_kind: Option<String>,
    latest_epoch: i64,
}

impl ActivationRow {
    fn duplicate(
        &self,
        session: SageAgentSessionId,
        epoch: RuntimeEpoch,
    ) -> Result<SessionMutation, StoreError> {
        SessionMutation::duplicate(
            session,
            Some(epoch),
            parse_session_state(&self.session_state)?,
            self.session_revision,
            self.projection_revision,
        )
    }
}

/// Commits this epoch's valid negotiation for the same native session.
/// Capabilities may change across epochs; a duplicate within a running
/// epoch must match the capabilities that epoch already committed.
pub fn complete_activation(
    connection: &mut rusqlite::Connection,
    command: CompleteActivationCommand,
) -> Result<SessionMutation, StoreError> {
    validate_completion(&command)?;
    let transaction = connection.transaction()?;
    let row = activation_row(
        &transaction,
        &command.project_id,
        &command.chat_id,
        &command.session_id,
        command.runtime_epoch,
    )?;
    verify_digests(&row, &command.binding_digest, &command.artifact_digest)?;
    if row.epoch_state == "running" && matches!(row.session_state.as_str(), "ready" | "active") {
        if row.external_session_id.as_deref() == Some(command.external_session_id.as_str())
            && row.capabilities_json == command.capabilities_json
        {
            return row.duplicate(command.session_id, command.runtime_epoch);
        }
        return Err(StoreError::Conflict {
            resource: "activationResult",
        });
    }
    if row.epoch_state != "starting"
        || !matches!(row.session_state.as_str(), "starting" | "recovering")
    {
        return Err(StoreError::InvalidTransition {
            resource: "activationResult",
        });
    }
    if row.session_state == "starting" {
        if row.external_session_id.is_some() || row.capabilities_json != PENDING_CAPABILITIES_JSON {
            return Err(StoreError::Conflict {
                resource: "activationFill",
            });
        }
    } else if row.external_session_id.as_deref() != Some(command.external_session_id.as_str()) {
        return Err(StoreError::Conflict {
            resource: "activationResume",
        });
    }
    let change = ChatChange::begin(
        &transaction,
        &command.project_id,
        &command.chat_id,
        command.now_millis,
    )?;
    let session = &command.session_id;
    let epoch = command.runtime_epoch;
    ensure_one(
        transaction.execute(
            "UPDATE session_runtime_epochs SET state='running'
             WHERE session_id=?1 AND runtime_epoch=?2",
            params![session.as_str(), epoch.get() as i64],
        )?,
        "runtime epoch",
    )?;
    let revision = entity_revision_from_i64(row.session_revision)?
        .next()
        .map_err(|_| StoreError::CounterExhausted)?;
    ensure_one(
        transaction.execute(
            "UPDATE agent_sessions SET external_session_id=?2,capabilities_json=?3,
             state='ready',residency='hot',revision=?4,projection_revision=?5,updated_at=?6
             WHERE id=?1",
            params![
                session.as_str(),
                command.external_session_id.as_str(),
                command.capabilities_json,
                revision.get() as i64,
                change.projection.get() as i64,
                command.now_millis
            ],
        )?,
        "session",
    )?;
    let payload = serde_json::json!({"runtimeEpoch": epoch.get()});
    change.record(session, "activationReady", "committed", payload)?;
    change.publish_quietly()?;
    let completed = change.applied(session, Some(epoch), SessionState::Ready, revision);
    commit(transaction)?;
    Ok(completed)
}

pub(crate) fn fail_activation(
    connection: &mut rusqlite::Connection,
    command: FailActivationCommand,
) -> Result<SessionMutation, StoreError> {
    if !matches!(
        command.terminal,
        SessionState::Failed | SessionState::Incompatible
    ) || !valid_digest(&command.binding_digest)
        || !valid_digest(&command.artifact_digest)
    {
        return Err(StoreError::InvalidTransition {
            resource: "activationFailure",
        });
    }
    let transaction = connection.transaction()?;
    let row = activation_row(
        &transaction,
        &command.project_id,
        &command.chat_id,
        &command.session_id,
        command.runtime_epoch,
    )?;
    verify_digests(&row, &command.binding_digest, &command.artifact_digest)?;
    if row.epoch_state == "failed" && parse_session_state(&row.session_state)? == command.terminal {
        if row.exit_kind.as_deref() == Some(command.exit_kind.as_str()) {
            return row.duplicate(command.session_id, command.runtime_epoch);
        }
        return Err(StoreError::TerminalConflict {
            resource: "activationFailure",
        });
    }
    if row.epoch_state != "starting"
        || !matches!(row.session_state.as_str(), "starting" | "recovering")
    {
        return Err(StoreError::InvalidTransition {
            resource: "activationFailure",
        });
    }
    let change = ChatChange::begin(
        &transaction,
        &command.project_id,
        &command.chat_id,
        command.now_millis,
    )?;
    let session = &command.session_id;
    let epoch = command.runtime_epoch;
    change.end_epoch(session, epoch, "failed", command.exit_kind.as_str())?;
    change.remove_head(session)?;
    let payload = serde_json::json!({"runtimeEpoch": epoch.get()});
    change.record(session, "activationFailed", "committed", payload)?;
    let revision = change.move_session(
        session,
        row.session_revision,
        command.terminal,
        Residency::Cold,
    )?;
    change.publish_quietly()?;
    let failed = change.applied(session, Some(epoch), command.terminal, revision);
    commit(transaction)?;
    Ok(failed)
}

fn validate_completion(command: &CompleteActivationCommand) -> Result<(), StoreError> {
    let capabilities = serde_json::from_str::<CapabilitySnapshotV1>(&command.capabilities_json)
        .map_err(|_| StoreError::Corrupt("activation result"))?;
    let canonical = serde_json::to_string(&capabilities)
        .map_err(|_| StoreError::Corrupt("activation result"))?;
    if !valid_digest(&command.binding_digest)
        || !valid_digest(&command.artifact_digest)
        || command.capabilities_json.len() > LIMITS.wire.capability_metadata_bytes as usize
        || capabilities.protocol_version.as_str() == "pending"
        || canonical != command.capabilities_json
    {
        return Err(StoreError::Corrupt("activation result"));
    }
    Ok(())
}
fn activation_row(
    connection: &rusqlite::Connection,
    project: &SageProjectId,
    chat: &SageChatId,
    session: &SageAgentSessionId,
    epoch: RuntimeEpoch,
) -> Result<ActivationRow, StoreError> {
    connection
        .query_row(
            "SELECT s.state,s.external_session_id,s.capabilities_json,s.revision,
                    s.projection_revision,s.binding_digest,e.state,e.artifact_digest,e.exit_kind,
                    (SELECT MAX(latest.runtime_epoch) FROM session_runtime_epochs latest
                     WHERE latest.session_id=s.id)
             FROM agent_sessions s JOIN session_runtime_epochs e ON e.session_id=s.id
             WHERE s.project_id=?1 AND s.chat_id=?2 AND s.id=?3 AND e.runtime_epoch=?4",
            params![
                project.as_str(),
                chat.as_str(),
                session.as_str(),
                epoch.get() as i64
            ],
            |row| {
                Ok(ActivationRow {
                    session_state: row.get(0)?,
                    external_session_id: row.get(1)?,
                    capabilities_json: row.get(2)?,
                    session_revision: row.get(3)?,
                    projection_revision: row.get(4)?,
                    binding_digest: row.get(5)?,
                    epoch_state: row.get(6)?,
                    artifact_digest: row.get(7)?,
                    exit_kind: row.get(8)?,
                    latest_epoch: row.get(9)?,
                })
            },
        )
        .optional()?
        .ok_or(StoreError::Conflict {
            resource: "activationOwner",
        })
}
fn verify_digests(row: &ActivationRow, binding: &str, artifact: &str) -> Result<(), StoreError> {
    if row.binding_digest != binding || row.artifact_digest.as_deref() != Some(artifact) {
        return Err(StoreError::Conflict {
            resource: "activationDigest",
        });
    }
    Ok(())
}
