use rusqlite::Transaction;

use crate::acp::store::StoreError;
use sage_acp_protocol::lifecycle::TurnTerminalReason;

use super::AdapterStoreOwner;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TurnTerminalReasonCommand {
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
    crate::acp::store::terminal_reason::record_in_with_reset(
        transaction,
        owner.into(),
        command.reason,
        command.message.as_deref(),
        command.remediation.as_deref(),
        command.resets_at_ms,
        command.now_millis,
    )
}
