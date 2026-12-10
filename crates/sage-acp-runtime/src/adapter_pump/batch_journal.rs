use std::future::Future;

use sage_acp_core::PumpIntent;
use sage_acp_protocol::{
    contract::ProjectionRevision, lifecycle::ServerRequestState, permissions::PermissionIntent,
};
use sage_acp_store::AdapterTurnCursor;

use super::events::DurableAdapterEvent;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalReceipt {
    pub projection_revision: ProjectionRevision,
    turn_cursor: AdapterTurnCursor,
    pub child_projection_epoch: Option<u64>,
    applied: bool,
}

impl JournalReceipt {
    pub(crate) fn committed(
        projection_revision: ProjectionRevision,
        turn_cursor: AdapterTurnCursor,
    ) -> Self {
        Self {
            projection_revision,
            turn_cursor,
            child_projection_epoch: None,
            applied: true,
        }
    }

    pub(crate) fn with_applied(mut self, applied: bool) -> Self {
        self.applied = applied;
        self
    }

    pub(crate) fn applied(&self) -> bool {
        self.applied
    }

    pub(crate) fn with_child_projection_epoch(mut self, epoch: Option<u64>) -> Self {
        self.child_projection_epoch = epoch;
        self
    }

    pub fn turn_cursor(&self) -> &AdapterTurnCursor {
        &self.turn_cursor
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalRejectReason {
    Capacity,
    Conflict,
    InvalidTransition,
    TerminalConflict,
    Corrupt,
    PayloadTooLarge,
    BatchShape,
    Database,
    CounterExhausted,
    Closed,
    Deadline,
    ScopeOrShape,
    Other,
}

impl JournalRejectReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Capacity => "capacity",
            Self::Conflict => "conflict",
            Self::InvalidTransition => "invalidTransition",
            Self::TerminalConflict => "terminalConflict",
            Self::Corrupt => "corrupt",
            Self::PayloadTooLarge => "payloadTooLarge",
            Self::BatchShape => "batchShape",
            Self::Database => "database",
            Self::CounterExhausted => "counterExhausted",
            Self::Closed => "closed",
            Self::Deadline => "deadline",
            Self::ScopeOrShape => "scopeOrShape",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PumpJournalError {
    #[error("durable adapter batch was rejected ({0:?})")]
    Rejected(JournalRejectReason),
    #[error("durable adapter commit outcome is unknown")]
    CommitUnknown,
}

pub trait AdapterBatchJournal: Send {
    fn commit(
        &mut self,
        events: Vec<DurableAdapterEvent>,
        actual_bytes: usize,
    ) -> impl Future<Output = Result<JournalReceipt, PumpJournalError>> + Send;

    fn transition_permission(
        &mut self,
        _intent: &PermissionIntent,
        _state: ServerRequestState,
        _now_millis: i64,
    ) -> impl Future<Output = Result<ProjectionRevision, PumpJournalError>> + Send {
        async { Err(PumpJournalError::Rejected(JournalRejectReason::Other)) }
    }

    #[cfg(feature = "fixture")]
    fn first_normalized_item_accepted(&mut self) {}

    fn try_rebind(self, _intent: PumpIntent) -> Result<Self, (Self, PumpJournalError)>
    where
        Self: Sized,
    {
        Err((self, PumpJournalError::Rejected(JournalRejectReason::Other)))
    }
}
