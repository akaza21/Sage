use rusqlite::{OptionalExtension, Transaction, params};

use sage_acp_protocol::lifecycle::{Residency, SessionState, TurnState};

use super::{
    StoreError,
    chat_change::{ChatChange, SessionMutation},
    facts::commit,
    sessions::CloseSessionCommand,
    state::parse_session_state,
    store_error::ensure_one,
    terminalize::terminalize_epoch,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalizeCloseCommand {
    pub request: CloseSessionCommand,
}

struct ClosingRow {
    state: SessionState,
    revision: i64,
    projection_revision: i64,
}

impl ClosingRow {
    fn load(
        transaction: &Transaction<'_>,
        command: &CloseSessionCommand,
    ) -> Result<Self, StoreError> {
        let (state, revision, projection_revision): (String, i64, i64) = transaction
            .query_row(
                "SELECT state,revision,projection_revision FROM agent_sessions
                 WHERE project_id=?1 AND chat_id=?2 AND id=?3",
                params![
                    command.project_id.as_str(),
                    command.chat_id.as_str(),
                    command.session_id.as_str()
                ],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
            .ok_or(StoreError::Conflict {
                resource: "session",
            })?;
        Ok(Self {
            state: parse_session_state(&state)?,
            revision,
            projection_revision,
        })
    }

    fn duplicate(self, command: CloseSessionCommand) -> Result<SessionMutation, StoreError> {
        SessionMutation::duplicate(
            command.session_id,
            Some(command.runtime_epoch),
            self.state,
            self.revision,
            self.projection_revision,
        )
    }
}

/// It deliberately does not claim that the process or session is closed.
pub fn close_session(
    connection: &mut rusqlite::Connection,
    command: CloseSessionCommand,
) -> Result<SessionMutation, StoreError> {
    let transaction = connection.transaction()?;
    let row = ClosingRow::load(&transaction, &command)?;
    if matches!(row.state, SessionState::Closing | SessionState::Closed) {
        ensure_same_intent(&transaction, &command)?;
        return row.duplicate(command);
    }
    if matches!(row.state, SessionState::Failed | SessionState::Incompatible) {
        return Err(StoreError::TerminalConflict {
            resource: "session",
        });
    }
    let change = ChatChange::begin_on_view(
        &transaction,
        &command.project_id,
        &command.chat_id,
        command.expected_projection_revision,
        command.now_millis,
    )?;
    let session = &command.session_id;
    let epoch = command.runtime_epoch;
    let epoch_state = epoch_state(&transaction, &command)?;
    if !matches!(epoch_state.as_str(), "starting" | "running" | "terminating") {
        return Err(StoreError::Conflict {
            resource: "runtimeEpoch",
        });
    }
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
    let row = ClosingRow::load(&transaction, &command)?;
    ensure_same_intent(&transaction, &command)?;
    let epoch_state = epoch_state(&transaction, &command)?;
    if row.state == SessionState::Closed && epoch_state == "exited" {
        return row.duplicate(command);
    }
    if row.state != SessionState::Closing || epoch_state != "terminating" {
        return Err(StoreError::InvalidTransition {
            resource: "closeFinalize",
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
    terminalize_epoch(
        &transaction,
        &command.project_id,
        &command.chat_id,
        session,
        epoch,
        TurnState::Cancelled,
        "closeFinalized",
        change.projection,
        command.now_millis,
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
        .query_row(
            "SELECT state FROM session_runtime_epochs WHERE session_id=?1 AND runtime_epoch=?2",
            params![
                command.session_id.as_str(),
                command.runtime_epoch.get() as i64
            ],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(StoreError::Conflict {
            resource: "runtimeEpoch",
        })
}

fn ensure_same_intent(
    transaction: &Transaction<'_>,
    command: &CloseSessionCommand,
) -> Result<(), StoreError> {
    let epoch: Option<i64> = transaction
        .query_row(
            "SELECT json_extract(payload_json,'$.runtimeEpoch') FROM session_facts
             WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND kind='sessionCloseIntent'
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
    if epoch != Some(command.runtime_epoch.get() as i64) {
        return Err(StoreError::Conflict {
            resource: "clientIntent",
        });
    }
    Ok(())
}
