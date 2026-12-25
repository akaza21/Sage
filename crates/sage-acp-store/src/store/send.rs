use crate::store::store_error::require;
use rusqlite::{OptionalExtension, Transaction, params};

use sage_acp_protocol::{
    contract::RuntimeEpoch,
    lifecycle::{DeliveryState, TurnState, TurnTerminalOutcome, TurnTerminalReason},
};

use super::{
    MutationDisposition, SendObservation, StoreError, StoredName, TurnMutation,
    TurnMutationCommand,
    facts::{SessionWrite, commit, entity_revision_from_i64, session_projection},
    owner::Owner,
    store_error::ensure_one,
    terminal_reason,
};

#[cfg(any(test, feature = "test-support"))]
pub fn begin_send(
    connection: &mut rusqlite::Connection,
    command: TurnMutationCommand,
) -> Result<TurnMutation, StoreError> {
    let transaction = connection.transaction()?;
    let mutation = begin_send_in(&transaction, command)?;
    commit(transaction)?;
    Ok(mutation)
}

pub(super) fn begin_send_in(
    transaction: &Transaction<'_>,
    command: TurnMutationCommand,
) -> Result<TurnMutation, StoreError> {
    transition_turn_in(
        transaction,
        command,
        TurnState::Sending,
        DeliveryState::Writing,
        "sendStarted",
    )
}

#[cfg(any(test, feature = "test-support"))]
pub fn record_send_observation(
    connection: &mut rusqlite::Connection,
    command: TurnMutationCommand,
    observation: SendObservation,
) -> Result<TurnMutation, StoreError> {
    let transaction = connection.transaction()?;
    let mutation = record_send_observation_in(&transaction, command, observation, None)?;
    commit(transaction)?;
    Ok(mutation)
}

pub(super) fn record_send_observation_in(
    transaction: &Transaction<'_>,
    command: TurnMutationCommand,
    observation: SendObservation,
    outcome: Option<TurnTerminalOutcome>,
) -> Result<TurnMutation, StoreError> {
    let StoredTurn {
        state, delivery, ..
    } = StoredTurn::load(transaction, &command, command.owner.runtime_epoch)?;
    let (next_state, next_delivery, fact) = match (observation, state, delivery) {
        (SendObservation::ProcessLost, TurnState::Failed, DeliveryState::NotWritten) => {
            (state, delivery, "sendFailedBeforeWrite")
        }
        (SendObservation::ProcessLost, TurnState::Failed, DeliveryState::ZeroBytes) => {
            (state, delivery, "sendFailedZeroBytes")
        }
        (
            SendObservation::ProcessLost,
            TurnState::DeliveryUnknown,
            DeliveryState::PossibleBytes | DeliveryState::CompleteBytes,
        ) => (state, delivery, "sendDeliveryUnknown"),
        (SendObservation::ProcessLost, TurnState::Interrupted, _) => {
            (state, delivery, "turnInterrupted")
        }
        (
            SendObservation::ProcessLost,
            TurnState::Cancelled,
            DeliveryState::NotWritten | DeliveryState::ZeroBytes,
        ) => (state, delivery, "turnCancelled"),
        (SendObservation::ProcessLost, TurnState::Queued, DeliveryState::NotWritten) => (
            TurnState::Cancelled,
            DeliveryState::NotWritten,
            "turnCancelled",
        ),
        (SendObservation::ZeroBytes, TurnState::Sending, DeliveryState::Writing) => (
            TurnState::Sending,
            DeliveryState::ZeroBytes,
            "sendZeroBytes",
        ),
        (SendObservation::PossibleBytes, TurnState::Sending, DeliveryState::Writing) => (
            TurnState::DeliveryUnknown,
            DeliveryState::PossibleBytes,
            "sendDeliveryUnknown",
        ),
        (SendObservation::CompleteBytes, TurnState::Sending, DeliveryState::Writing) => (
            TurnState::Sending,
            DeliveryState::CompleteBytes,
            "sendCompleteBytes",
        ),
        (
            SendObservation::Correlated,
            TurnState::Sending,
            DeliveryState::Writing | DeliveryState::PossibleBytes | DeliveryState::CompleteBytes,
        ) => (
            TurnState::Running,
            DeliveryState::Correlated,
            "sendCorrelated",
        ),
        (
            SendObservation::ProcessLost,
            TurnState::Sending,
            DeliveryState::NotWritten | DeliveryState::ZeroBytes,
        ) => (TurnState::Failed, delivery, "sendFailedZeroBytes"),
        (SendObservation::ProcessLost, TurnState::Sending, DeliveryState::Writing) => (
            TurnState::DeliveryUnknown,
            DeliveryState::PossibleBytes,
            "sendDeliveryUnknown",
        ),
        (
            SendObservation::ProcessLost,
            TurnState::Sending,
            DeliveryState::PossibleBytes | DeliveryState::CompleteBytes,
        ) => (TurnState::DeliveryUnknown, delivery, "sendDeliveryUnknown"),
        (
            SendObservation::ProcessLost,
            TurnState::Cancelling,
            DeliveryState::NotWritten | DeliveryState::ZeroBytes,
        ) => (TurnState::Cancelled, delivery, "turnCancelled"),
        (SendObservation::ProcessLost, TurnState::Cancelling, DeliveryState::Writing) => (
            TurnState::DeliveryUnknown,
            DeliveryState::PossibleBytes,
            "sendDeliveryUnknown",
        ),
        (
            SendObservation::ProcessLost,
            TurnState::Cancelling,
            DeliveryState::PossibleBytes | DeliveryState::CompleteBytes,
        ) => (TurnState::DeliveryUnknown, delivery, "sendDeliveryUnknown"),
        (SendObservation::ProcessLost, TurnState::Cancelling, DeliveryState::Correlated) => {
            (TurnState::Interrupted, delivery, "turnInterrupted")
        }
        (
            SendObservation::ProcessLost,
            TurnState::Running
            | TurnState::WaitingModel
            | TurnState::WaitingTool
            | TurnState::WaitingApproval
            | TurnState::WaitingUser,
            _,
        ) => (TurnState::Interrupted, delivery, "turnInterrupted"),
        _ => return Err(StoreError::InvalidTransition("send")),
    };
    let mutation = transition_turn_in(
        transaction,
        command.clone(),
        next_state,
        next_delivery,
        fact,
    )?;
    if matches!(
        next_state,
        TurnState::Failed
            | TurnState::Cancelled
            | TurnState::Interrupted
            | TurnState::DeliveryUnknown
    ) && (mutation.disposition == MutationDisposition::Applied || outcome.is_some())
    {
        let outcome = outcome.unwrap_or_else(|| TurnTerminalReason::Other.into());
        terminal_reason::record_in(
            transaction,
            (&command).into(),
            command.owner.runtime_epoch,
            &outcome,
            command.now_millis,
        )?;
    }
    Ok(mutation)
}

pub(crate) fn transition_turn(
    connection: &mut rusqlite::Connection,
    command: TurnMutationCommand,
    next_state: TurnState,
    next_delivery: DeliveryState,
    fact_kind: &'static str,
) -> Result<TurnMutation, StoreError> {
    let transaction = connection.transaction()?;
    let mutation = transition_turn_in(&transaction, command, next_state, next_delivery, fact_kind)?;
    commit(transaction)?;
    Ok(mutation)
}

pub(super) fn transition_turn_in(
    transaction: &Transaction<'_>,
    command: TurnMutationCommand,
    next_state: TurnState,
    next_delivery: DeliveryState,
    fact_kind: &'static str,
) -> Result<TurnMutation, StoreError> {
    let stored = StoredTurn::load(transaction, &command, command.owner.runtime_epoch)?;
    let (current_state, current_delivery) = (stored.state, stored.delivery);
    if current_state.is_terminal() {
        if current_state == next_state && current_delivery == next_delivery {
            return stored.duplicate(transaction, command.owner.session_id.as_str());
        }
        return Err(StoreError::TerminalConflict("turn"));
    }
    let expected = entity_revision_from_i64(stored.revision)?;
    require(expected == command.expected_revision, "turnRevision")?;
    if current_state != next_state && !current_state.can_transition_to(next_state) {
        return Err(StoreError::InvalidTransition("turn"));
    }
    if !delivery_can_transition(current_delivery, next_delivery) {
        return Err(StoreError::InvalidTransition("delivery"));
    }
    let next_revision = expected.next().map_err(|_| StoreError::CounterExhausted)?;
    let write = SessionWrite::begin(transaction, &command, command.now_millis)?;
    if current_delivery == DeliveryState::Writing && next_delivery == DeliveryState::Correlated {
        ensure_one(
            transaction.execute(
                "UPDATE turns SET delivery_state='possibleBytes' WHERE id=?1",
                [command.turn_id.as_str()],
            )?,
            "turn",
        )?;
    }
    let terminal_at = next_state.is_terminal().then_some(command.now_millis);
    ensure_one(
        transaction.execute(
            "UPDATE turns SET state=?2, delivery_state=?3, revision=?4, updated_at=?5,
         terminal_at=?6 WHERE id=?1",
            params![
                command.turn_id.as_str(),
                next_state.as_str(),
                next_delivery.as_str(),
                next_revision.get() as i64,
                command.now_millis,
                terminal_at
            ],
        )?,
        "turn",
    )?;
    write.state_fact(fact_kind, command.turn_id.as_str(), next_state.as_str())?;
    write.publish()?;
    Ok(TurnMutation {
        state: next_state,
        delivery_state: next_delivery,
        revision: next_revision,
        projection_revision: write.projection,
        disposition: MutationDisposition::Applied,
    })
}

pub(super) struct StoredTurn {
    pub(super) state: TurnState,
    pub(super) delivery: DeliveryState,
    pub(super) revision: i64,
}

impl StoredTurn {
    pub(super) fn load<'a>(
        connection: &rusqlite::Connection,
        owner: impl Into<Owner<'a>>,
        epoch: RuntimeEpoch,
    ) -> Result<Self, StoreError> {
        let owner = owner.into();
        let (state, delivery, revision): (String, String, i64) = connection
            .query_row(
                "SELECT state,delivery_state,revision FROM turns
                 WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND id=?4
                   AND runtime_epoch=?5",
                params![
                    owner.project,
                    owner.chat,
                    owner.session,
                    owner.turn,
                    epoch.get() as i64
                ],
                |row| row.try_into(),
            )
            .optional()?
            .ok_or(StoreError::Conflict("turn"))?;
        Ok(Self {
            state: TurnState::stored(&state)?,
            delivery: DeliveryState::stored(&delivery)?,
            revision,
        })
    }

    pub(super) fn duplicate(
        &self,
        connection: &rusqlite::Connection,
        session: &str,
    ) -> Result<TurnMutation, StoreError> {
        Ok(TurnMutation {
            state: self.state,
            delivery_state: self.delivery,
            revision: entity_revision_from_i64(self.revision)?,
            projection_revision: session_projection(connection, session)?,
            disposition: MutationDisposition::Duplicate,
        })
    }
}

fn delivery_can_transition(old: DeliveryState, new: DeliveryState) -> bool {
    old == new
        || matches!(
            (old, new),
            (
                DeliveryState::NotWritten,
                DeliveryState::Writing | DeliveryState::ZeroBytes
            ) | (DeliveryState::ZeroBytes, DeliveryState::Writing)
                | (
                    DeliveryState::Writing,
                    DeliveryState::ZeroBytes
                        | DeliveryState::PossibleBytes
                        | DeliveryState::CompleteBytes
                        | DeliveryState::Correlated
                )
                | (
                    DeliveryState::PossibleBytes | DeliveryState::CompleteBytes,
                    DeliveryState::Correlated
                )
        )
}
