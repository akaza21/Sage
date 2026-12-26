use rusqlite::Transaction;

use crate::store::StoreError;
use sage_acp_protocol::lifecycle::{TurnTerminalOutcome, TurnTerminalReason};

use super::AdapterStoreOwner;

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
