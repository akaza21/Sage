use rusqlite::Transaction;

use crate::store::StoreError;
use sage_acp_protocol::lifecycle::{TurnState, TurnTerminalOutcome, TurnTerminalReason};

use super::{AdapterInboundEvent, AdapterStoreOwner};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnTerminalReasonCommand {
    pub reason: TurnTerminalReason,
    pub message: Option<String>,
    pub remediation: Option<String>,
    pub resets_at_ms: Option<i64>,
    pub now_millis: i64,
}

pub(super) fn apply(
    transaction: &Transaction<'_>,
    owner: &AdapterStoreOwner,
    command: &TurnTerminalReasonCommand,
) -> Result<bool, StoreError> {
    let outcome = TurnTerminalOutcome {
        reason: command.reason,
        message: command.message.clone(),
        remediation: command.remediation.clone(),
        resets_at_ms: command.resets_at_ms,
    };
    crate::store::terminal_reason::record_in(
        transaction,
        owner.into(),
        owner.owner.runtime_epoch,
        &outcome,
        command.now_millis,
    )
}

pub(super) fn user_cancel_terminal(state: TurnState) -> bool {
    matches!(state, TurnState::Cancelled | TurnState::Interrupted)
}

fn ends_a_stopped_turn(state: TurnState) -> bool {
    user_cancel_terminal(state) || state == TurnState::Completed
}

pub(super) fn contains_user_cancel_terminal(events: &[AdapterInboundEvent]) -> bool {
    events.iter().any(|event| {
        matches!(event, AdapterInboundEvent::Turn { state, .. } if ends_a_stopped_turn(*state))
    })
}

pub(super) fn stopped_turn_now_millis(events: &[AdapterInboundEvent]) -> i64 {
    events
        .iter()
        .filter_map(|event| match event {
            AdapterInboundEvent::Turn {
                state, now_millis, ..
            } if ends_a_stopped_turn(*state) => Some(*now_millis),
            _ => None,
        })
        .max()
        .unwrap_or_default()
}
