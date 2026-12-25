use rusqlite::Transaction;

use sage_acp_protocol::lifecycle::{DeliveryState, TurnState};

use super::super::{
    AdapterStoreOwner, AdapterTurnCursor, MutationDisposition, StoreError, TurnMutation,
    TurnMutationCommand,
    facts::entity_revision_from_i64,
    send::{StoredTurn, transition_turn_in},
    terminalize::terminalize_turn_descendants,
};

pub(super) fn apply(
    transaction: &Transaction<'_>,
    owner: &AdapterStoreOwner,
    next: TurnState,
    now_millis: i64,
) -> Result<TurnMutation, StoreError> {
    let stored = StoredTurn::load(transaction, owner, owner.runtime_epoch)?;
    let (state, delivery) = (stored.state, stored.delivery);
    let next = match (state, next) {
        (TurnState::Cancelling | TurnState::Cancelled, TurnState::Completed) => {
            TurnState::Cancelled
        }
        _ => next,
    };
    if state.is_terminal() {
        return if state == next {
            stored.duplicate(transaction, owner.session_id.as_str())
        } else {
            Err(StoreError::TerminalConflict("turn"))
        };
    }
    if state == next {
        return stored.duplicate(transaction, owner.session_id.as_str());
    }
    let next = match next {
        TurnState::Sending
        | TurnState::Running
        | TurnState::WaitingModel
        | TurnState::WaitingTool
        | TurnState::WaitingApproval
        | TurnState::WaitingUser
            if state == TurnState::Cancelling =>
        {
            let first_sign_of_the_agent = next != TurnState::Sending
                && matches!(
                    delivery,
                    DeliveryState::Writing
                        | DeliveryState::PossibleBytes
                        | DeliveryState::CompleteBytes
                );
            if !first_sign_of_the_agent {
                return stored.duplicate(transaction, owner.session_id.as_str());
            }
            TurnState::Cancelling
        }
        _ => next,
    };
    let next_delivery = match next {
        TurnState::Cancelling if state == TurnState::Cancelling => DeliveryState::Correlated,
        TurnState::Running if state == TurnState::Sending => match delivery {
            DeliveryState::Writing
            | DeliveryState::PossibleBytes
            | DeliveryState::CompleteBytes => DeliveryState::Correlated,
            _ => {
                return Err(StoreError::InvalidTransition("adapterCorrelation"));
            }
        },
        TurnState::Cancelled | TurnState::Interrupted | TurnState::Failed
            if matches!(state, TurnState::Cancelling | TurnState::Sending) =>
        {
            delivery
        }
        TurnState::Running
        | TurnState::WaitingModel
        | TurnState::WaitingTool
        | TurnState::WaitingApproval
        | TurnState::WaitingUser
        | TurnState::Completed
        | TurnState::Interrupted
        | TurnState::Cancelled
        | TurnState::Failed
            if delivery == DeliveryState::Correlated =>
        {
            delivery
        }
        _ => {
            return Err(StoreError::InvalidTransition("adapterTurnState"));
        }
    };
    let mutation = transition_turn_in(
        transaction,
        TurnMutationCommand {
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            runtime_epoch: owner.runtime_epoch,
            turn_id: owner.turn_id.clone(),
            expected_revision: entity_revision_from_i64(stored.revision)?,
            now_millis,
        },
        next,
        next_delivery,
        if next.is_terminal() {
            "turnTerminal"
        } else {
            "turnRuntimeState"
        },
    )?;
    if next.is_terminal() && mutation.disposition == MutationDisposition::Applied {
        terminalize_turn_descendants(
            transaction,
            &owner.session_id,
            owner.runtime_epoch,
            &owner.turn_id,
            now_millis,
        )?;
    }
    Ok(mutation)
}

pub(super) fn cursor(
    transaction: &Transaction<'_>,
    owner: &AdapterStoreOwner,
) -> Result<AdapterTurnCursor, StoreError> {
    let turn = StoredTurn::load(transaction, owner, owner.runtime_epoch)?
        .duplicate(transaction, owner.session_id.as_str())?;
    Ok(AdapterTurnCursor {
        turn_id: owner.turn_id.clone(),
        state: turn.state,
        delivery_state: turn.delivery_state,
        revision: turn.revision,
        projection_revision: turn.projection_revision,
    })
}
