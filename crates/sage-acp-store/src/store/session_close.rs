use rusqlite::{Transaction, params};

use sage_acp_protocol::lifecycle::{Residency, SessionState, TurnState};

use super::{
    StoreError,
    chat_change::{ChatChange, SessionMutation, StoredSession, committed_epoch},
    facts::commit,
    rows::Rows,
    sessions::CloseSessionCommand,
    store_error::{ensure_one, require},
    terminalize::terminalize_epoch,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalizeCloseCommand {
    pub request: CloseSessionCommand,
}

/// It deliberately does not claim that the process or session is closed.
pub fn close_session(
    connection: &mut rusqlite::Connection,
    command: CloseSessionCommand,
) -> Result<SessionMutation, StoreError> {
    let transaction = connection.transaction()?;
    let row = StoredSession::load(&transaction, &command.owner)?;
    if matches!(row.state, SessionState::Closing | SessionState::Closed) {
        ensure_same_intent(&transaction, &command)?;
        return row.duplicate(&command.owner);
    }
    if matches!(row.state, SessionState::Failed | SessionState::Incompatible) {
        return Err(StoreError::TerminalConflict("session"));
    }
    let change = ChatChange::begin_on_view(
        &transaction,
        &command.owner.project_id,
        &command.owner.chat_id,
        command.expected_projection_revision,
        command.now_millis,
    )?;
    let session = &command.owner.session_id;
    let epoch = command.owner.runtime_epoch;
    let epoch_state = epoch_state(&transaction, &command)?;
    require(
        matches!(epoch_state.as_str(), "starting" | "running" | "terminating"),
        "runtimeEpoch",
    )?;
    if epoch_state != "terminating" {
        ensure_one(
            transaction.execute(
                "UPDATE session_runtime_epochs SET state='terminating'
                 WHERE session_id=?1 AND runtime_epoch=?2",
                params![session.as_str(), epoch.get() as i64],
            )?,
            "runtime epoch",
        )?;
    }
    let revision =
        change.move_session(session, row.revision, SessionState::Closing, Residency::Hot)?;
    change.record_intent(
        session,
        Some(epoch),
        "sessionCloseIntent",
        &command.client_intent_id,
    )?;
    change.publish_quietly()?;
    let closing = change.applied(session, Some(epoch), SessionState::Closing, revision);
    commit(transaction)?;
    Ok(closing)
}

/// Called only by the process supervisor after it has observed zero surviving
/// descendants for the exact runtime epoch.
pub fn finalize_close_after_zero_process(
    connection: &mut rusqlite::Connection,
    command: FinalizeCloseCommand,
) -> Result<SessionMutation, StoreError> {
    let command = command.request;
    let transaction = connection.transaction()?;
    let row = StoredSession::load(&transaction, &command.owner)?;
    ensure_same_intent(&transaction, &command)?;
    let epoch_state = epoch_state(&transaction, &command)?;
    if row.state == SessionState::Closed && epoch_state == "exited" {
        return row.duplicate(&command.owner);
    }
    if row.state != SessionState::Closing || epoch_state != "terminating" {
        return Err(StoreError::InvalidTransition("closeFinalize"));
    }
    let change = ChatChange::begin_for(&transaction, &command.owner, command.now_millis)?;
    let session = &command.owner.session_id;
    let epoch = command.owner.runtime_epoch;
    terminalize_epoch(
        &change.write(session),
        epoch,
        TurnState::Cancelled,
        "closeFinalized",
    )?;
    change.end_epoch(session, epoch, "exited", "userClose")?;
    change.remove_head(session)?;
    let revision =
        change.move_session(session, row.revision, SessionState::Closed, Residency::Cold)?;
    change.publish_quietly()?;
    let closed = change.applied(session, Some(epoch), SessionState::Closed, revision);
    commit(transaction)?;
    Ok(closed)
}

fn epoch_state(
    transaction: &Transaction<'_>,
    command: &CloseSessionCommand,
) -> Result<String, StoreError> {
    transaction
        .maybe(
            "SELECT state FROM session_runtime_epochs WHERE session_id=?1 AND runtime_epoch=?2",
            params![
                command.owner.session_id.as_str(),
                command.owner.runtime_epoch.get() as i64
            ],
        )?
        .ok_or(StoreError::Conflict("runtimeEpoch"))
}

fn ensure_same_intent(
    transaction: &Transaction<'_>,
    command: &CloseSessionCommand,
) -> Result<(), StoreError> {
    let epoch = committed_epoch(
        transaction,
        &command.owner,
        "sessionCloseIntent",
        &command.client_intent_id,
    )?;
    require(
        epoch == Some(command.owner.runtime_epoch.get() as i64),
        "clientIntent",
    )
}
