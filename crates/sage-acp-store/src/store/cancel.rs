use rusqlite::{OptionalExtension, Transaction, params};
use sage_db::database::Database;

use sage_acp_protocol::{
    contract::{EntityRevision, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId},
    lifecycle::TurnState,
};

use super::{
    BeginCancelCommand, StoreError, TurnMutation,
    facts::{SessionWrite, commit, entity_revision_from_i64},
    send::{StoredTurn, transition_turn_in},
    state::StoredName,
};

pub fn begin_cancel(
    connection: &mut rusqlite::Connection,
    command: BeginCancelCommand,
) -> Result<TurnMutation, StoreError> {
    let transaction = connection.transaction()?;
    let mutation = begin_cancel_in(&transaction, command)?;
    commit(transaction)?;
    Ok(mutation)
}

/// A turn missing from the session reads as not terminal.
pub fn turn_is_terminal(
    database: &Database,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
    session_id: &SageAgentSessionId,
    turn_id: &SageTurnId,
) -> Result<bool, StoreError> {
    let state: Option<String> = database
        .connection()
        .query_row(
            "SELECT state FROM turns
             WHERE id=?1 AND project_id=?2 AND chat_id=?3 AND session_id=?4",
            params![
                turn_id.as_str(),
                project_id.as_str(),
                chat_id.as_str(),
                session_id.as_str()
            ],
            |row| row.get(0),
        )
        .optional()?;
    Ok(state
        .as_deref()
        .map(TurnState::stored)
        .transpose()?
        .is_some_and(TurnState::is_terminal))
}

pub(super) fn begin_cancel_in(
    transaction: &Transaction<'_>,
    command: BeginCancelCommand,
) -> Result<TurnMutation, StoreError> {
    let turn = &command.turn;
    let stored = StoredTurn::load(transaction, turn, turn.runtime_epoch)?;
    let (state, delivery) = (stored.state, stored.delivery);
    let revision = entity_revision_from_i64(stored.revision)?;
    if state == TurnState::Cancelling {
        let (original_revision, resulting_revision) =
            cancel_intent_revisions(transaction, &command)?;
        if resulting_revision > revision {
            return Err(StoreError::Corrupt("turn cancel intent outcome"));
        }
        if turn.expected_revision != revision && turn.expected_revision != original_revision {
            return Err(StoreError::Conflict("turnRevision"));
        }
        return stored.duplicate(transaction, turn.session_id.as_str());
    }
    if state.is_terminal() {
        return Err(StoreError::TerminalConflict("turn"));
    }
    if revision != turn.expected_revision {
        return Err(StoreError::Conflict("turnRevision"));
    }
    if !state.can_transition_to(TurnState::Cancelling) {
        return Err(StoreError::InvalidTransition("turnCancel"));
    }
    let mutation = transition_turn_in(
        transaction,
        command.turn.clone(),
        TurnState::Cancelling,
        delivery,
        "turnCancelling",
    )?;
    append_cancel_intent(transaction, &command, &mutation)?;
    Ok(mutation)
}

fn append_cancel_intent(
    transaction: &Transaction<'_>,
    command: &BeginCancelCommand,
    mutation: &TurnMutation,
) -> Result<(), StoreError> {
    let payload = serde_json::json!({
        "kind": "turnCancelIntent",
        "entityId": command.turn.turn_id.as_str(),
        "state": "cancelling",
        "clientIntentId": command.client_intent_id.as_str(),
        "expectedRevision": command.turn.expected_revision.get().to_string(),
        "resultingRevision": mutation.revision.get().to_string(),
    });
    SessionWrite {
        transaction,
        owner: (&command.turn).into(),
        projection: mutation.projection_revision,
        now_millis: command.turn.now_millis,
    }
    .fact("turnCancelIntent", &payload.to_string())
}

fn cancel_intent_revisions(
    transaction: &Transaction<'_>,
    command: &BeginCancelCommand,
) -> Result<(EntityRevision, EntityRevision), StoreError> {
    let row: (i64, Option<String>, Option<String>) = transaction.query_row(
        "SELECT COUNT(*), MIN(json_extract(payload_json,'$.expectedRevision')),
                MIN(json_extract(payload_json,'$.resultingRevision'))
         FROM session_facts
         WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND turn_id=?4
           AND kind='turnCancelIntent'
           AND json_extract(payload_json,'$.clientIntentId')=?5",
        params![
            command.turn.project_id.as_str(),
            command.turn.chat_id.as_str(),
            command.turn.session_id.as_str(),
            command.turn.turn_id.as_str(),
            command.client_intent_id.as_str()
        ],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    match row {
        (1, Some(expected), Some(resulting)) => {
            Ok((parse_revision(expected)?, parse_revision(resulting)?))
        }
        (0, _, _) => Err(StoreError::Conflict("cancelIntent")),
        _ => Err(StoreError::Corrupt("turn cancel intent")),
    }
}

fn parse_revision(value: String) -> Result<EntityRevision, StoreError> {
    EntityRevision::new(
        value
            .parse::<u64>()
            .map_err(|_| StoreError::Corrupt("turn cancel intent revision"))?,
    )
    .map_err(|_| StoreError::Corrupt("turn cancel intent revision"))
}
