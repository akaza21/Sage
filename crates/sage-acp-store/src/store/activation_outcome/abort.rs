use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId},
    lifecycle::{Residency, SessionState},
};

use super::{
    ChatChange, SessionMutation, StoreError, activation_row, commit, session_state_text,
    valid_digest, verify_digests,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AbortActivationCommand {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
    pub binding_digest: String,
    pub artifact_digest: String,
    pub category: ActivationAbortCategory,
    pub now_millis: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivationAbortCategory {
    LaunchFailure,
    AssemblyFailure,
    RuntimeHandoffFailure,
}

impl ActivationAbortCategory {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LaunchFailure => "launchFailure",
            Self::AssemblyFailure => "assemblyFailure",
            Self::RuntimeHandoffFailure => "runtimeHandoffFailure",
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "launchFailure" => Some(Self::LaunchFailure),
            "assemblyFailure" => Some(Self::AssemblyFailure),
            "runtimeHandoffFailure" => Some(Self::RuntimeHandoffFailure),
            _ => None,
        }
    }
}

pub fn abort_activation(
    connection: &mut rusqlite::Connection,
    command: AbortActivationCommand,
) -> Result<SessionMutation, StoreError> {
    if !valid_digest(&command.binding_digest) || !valid_digest(&command.artifact_digest) {
        return Err(StoreError::InvalidTransition {
            resource: "activationAbort",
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
    if row.latest_epoch != command.runtime_epoch.get() as i64 {
        return Err(StoreError::InvalidTransition {
            resource: "activationAbort",
        });
    }
    let restored = match (
        row.session_state.as_str(),
        row.external_session_id.as_deref(),
    ) {
        ("starting", None) => SessionState::Created,
        ("recovering", Some(_)) => SessionState::Ready,
        ("created", None) | ("ready", Some(_)) if row.epoch_state == "aborted" => {
            if row.exit_kind.as_deref() != Some(command.category.as_str()) {
                return Err(StoreError::TerminalConflict {
                    resource: "activationAbort",
                });
            }
            return row.duplicate(command.session_id, command.runtime_epoch);
        }
        _ => {
            return Err(StoreError::InvalidTransition {
                resource: "activationAbort",
            });
        }
    };
    if row.epoch_state != "starting" {
        return Err(StoreError::InvalidTransition {
            resource: "activationAbort",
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
    change.end_epoch(session, epoch, "aborted", command.category.as_str())?;
    let revision = change.move_session(session, row.session_revision, restored, Residency::Cold)?;
    let payload = serde_json::json!({
        "runtimeEpoch": epoch.get(),
        "category": command.category.as_str()
    });
    change.record(
        session,
        "activationAborted",
        session_state_text(restored),
        payload,
    )?;
    change.publish_quietly()?;
    let aborted = change.applied(session, Some(epoch), restored, revision);
    commit(transaction)?;
    Ok(aborted)
}
