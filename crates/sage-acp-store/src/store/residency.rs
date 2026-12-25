use rusqlite::OptionalExtension;
use sage_db::database::Database;

use sage_acp_protocol::{
    contract::RequiredText,
    lifecycle::{Residency, SessionState},
    scheduler::RuntimeOwner,
};

use super::{
    StoreError,
    chat_change::{ChatChange, SessionMutation},
    facts::{commit, owner_params},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParkSessionCommand {
    pub owner: RuntimeOwner,
    pub exit_kind: RequiredText<128>,
    pub now_millis: i64,
}

/// Records a proven zero-process boundary without closing the durable session.
/// A subsequent activation receives a new runtime epoch and exactly one
/// advertised resume/load attempt; this transition never replays a prompt.
pub fn park_session_after_zero_process(
    database: &Database,
    command: ParkSessionCommand,
) -> Result<SessionMutation, StoreError> {
    park_session_after_zero_process_in(&mut database.connection(), command)
}

pub(crate) fn park_session_after_zero_process_in(
    connection: &mut rusqlite::Connection,
    command: ParkSessionCommand,
) -> Result<SessionMutation, StoreError> {
    let transaction = connection.transaction()?;
    let row: (String, String, i64, i64, Option<String>) = transaction
        .query_row(
            "SELECT s.state,e.state,s.revision,s.projection_revision,e.exit_kind
             FROM agent_sessions s JOIN session_runtime_epochs e ON e.session_id=s.id
             WHERE s.project_id=?1 AND s.chat_id=?2 AND s.id=?3 AND e.runtime_epoch=?4",
            owner_params![command.owner],
            |row| row.try_into(),
        )
        .optional()?
        .ok_or(StoreError::Conflict("runtimeEpoch"))?;

    if row.0 == "ready" && row.1 == "exited" {
        if row.4.as_deref() != Some(command.exit_kind.as_str()) {
            return Err(StoreError::TerminalConflict("runtimeEpoch"));
        }
        return SessionMutation::duplicate(
            command.owner.session_id,
            Some(command.owner.runtime_epoch),
            SessionState::Ready,
            row.2,
            row.3,
        );
    }
    if !matches!(row.0.as_str(), "ready" | "active") || row.1 != "running" {
        return Err(StoreError::InvalidTransition("sessionPark"));
    }

    let change = ChatChange::begin_for(&transaction, &command.owner, command.now_millis)?;
    let session = &command.owner.session_id;
    let epoch = command.owner.runtime_epoch;
    change.end_epoch(session, epoch, "exited", command.exit_kind.as_str())?;
    let revision = change.move_session(session, row.2, SessionState::Ready, Residency::Cold)?;
    let payload = serde_json::json!({"runtimeEpoch": epoch.get()});
    change.record(session, "sessionParked", "cold", payload)?;
    change.publish_quietly()?;
    let parked = change.applied(session, Some(epoch), SessionState::Ready, revision);
    commit(transaction)?;
    Ok(parked)
}
