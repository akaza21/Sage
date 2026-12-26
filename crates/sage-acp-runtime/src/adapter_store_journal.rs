use std::sync::Arc;

use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_store::{
    RequestStateCommand, StoreCommit, StoreError, StoreMutation, StoreMutationResult,
};

use super::{
    adapter_pump::{
        AdapterBatchJournal, DurableAdapterEvent, JournalReceipt, JournalRejectReason,
        PumpJournalError,
    },
    journal::{JournalError, JournalHandle, JournalLane},
    process_driver::{DriverClock, SystemDriverClock},
};
use sage_acp_core::PumpIntent;

mod command;

use command::{build_command, reject};

pub struct SqliteAdapterBatchJournal {
    handle: JournalHandle,
    intent: PumpIntent,
    clock: Arc<dyn DriverClock>,
}

impl SqliteAdapterBatchJournal {
    pub fn new(handle: JournalHandle, intent: PumpIntent) -> Self {
        Self {
            handle,
            intent,
            clock: Arc::new(SystemDriverClock),
        }
    }

    async fn commit_one(
        &self,
        lane: JournalLane,
        mutation: StoreMutation,
    ) -> Result<StoreCommit, (&'static str, JournalError)> {
        let deadline = u64::try_from(self.clock.now_millis())
            .unwrap_or_default()
            .saturating_add(30_000);
        let ticket = self
            .handle
            .enqueue_one(lane, mutation, deadline)
            .map_err(|error| ("enqueue", error))?;
        ticket.committed().await.map_err(|error| ("commit", error))
    }
}

impl AdapterBatchJournal for SqliteAdapterBatchJournal {
    async fn commit(
        &mut self,
        events: Vec<DurableAdapterEvent>,
        actual_bytes: usize,
    ) -> Result<JournalReceipt, PumpJournalError> {
        let items: Vec<_> = events.iter().filter_map(logged_item).collect();
        let command = build_command(&self.intent, events, actual_bytes).inspect_err(|error| {
            let kinds: Vec<_> = items.iter().map(|(kind, _)| kind).collect();
            tracing::warn!(
                journal_phase = "preflight",
                ?error,
                ?kinds,
                "ACP adapter journal preflight rejected batch"
            );
        })?;
        let committed = self
            .commit_one(
                JournalLane::Data,
                StoreMutation::AdapterInboundBatch(command),
            )
            .await
            .map_err(|(phase, error)| {
                log_rejection(phase, &items, &error);
                map_journal(&error)
            })?;
        let projection_revision = committed.projection_revision;
        let Ok([StoreMutationResult::AdapterBatch(result)]) = <[_; 1]>::try_from(committed.results)
        else {
            return Err(reject(JournalRejectReason::ScopeOrShape));
        };
        if result.projection_revision != projection_revision
            || result.turn_cursor().projection_revision() != projection_revision
        {
            return Err(reject(JournalRejectReason::ScopeOrShape));
        }
        let applied = result.disposition == sage_acp_store::MutationDisposition::Applied;
        let child_projection_epoch = result.child_projection_epoch;
        Ok(
            JournalReceipt::committed(projection_revision, result.into_turn_cursor())
                .with_child_projection_epoch(child_projection_epoch)
                .with_applied(applied),
        )
    }

    async fn transition_permission(
        &mut self,
        intent: &sage_acp_protocol::permissions::PermissionIntent,
        state: ServerRequestState,
        now_millis: i64,
    ) -> Result<sage_acp_protocol::contract::ProjectionRevision, PumpJournalError> {
        let mutation = StoreMutation::RequestState(RequestStateCommand {
            owner: intent.owner.clone(),
            turn_id: intent.turn_id.clone(),
            request_id: intent.request_id.clone(),
            state,
            kept_answers: None,
            user_deny_note: None,
            now_millis,
        });
        let committed = self
            .commit_one(JournalLane::Control, mutation)
            .await
            .map_err(|(_, error)| map_journal(&error))?;
        match committed.results.as_slice() {
            [StoreMutationResult::Entity(entity)]
                if entity.projection_revision == committed.projection_revision =>
            {
                Ok(entity.projection_revision)
            }
            _ => Err(reject(JournalRejectReason::ScopeOrShape)),
        }
    }

    fn try_rebind(mut self, intent: PumpIntent) -> Result<Self, (Self, PumpJournalError)> {
        self.intent = intent;
        Ok(self)
    }
}

fn logged_item(event: &DurableAdapterEvent) -> Option<(&'static str, String)> {
    let (kind, id) = match event {
        DurableAdapterEvent::Item {
            external_item_id: id,
            payload,
            ..
        }
        | DurableAdapterEvent::ChildThreadItem {
            external_item_id: id,
            payload,
            ..
        }
        | DurableAdapterEvent::RuntimePayload {
            external_item_id: id,
            payload,
            ..
        }
        | DurableAdapterEvent::ChildLiveItem {
            item_id: id,
            payload,
            ..
        } => (payload.kind().as_str(), id.as_str()),
        DurableAdapterEvent::ActivityItem(activity) => (
            activity.payload.kind().as_str(),
            activity.external_item_id.as_str(),
        ),
        DurableAdapterEvent::FilePair {
            external_item_id, ..
        } => ("fileChangeDiff", external_item_id.as_str()),
        DurableAdapterEvent::PermissionRequest { intent, .. } => {
            ("permissionRequest", intent.external_request_id.as_str())
        }
        DurableAdapterEvent::PermissionResolved { request_id, .. } => {
            ("permissionResolved", request_id.as_str())
        }
        DurableAdapterEvent::ChildTurnStatus { child_turn_id, .. } => {
            ("childTurnStatus", child_turn_id.as_str())
        }
        DurableAdapterEvent::AgentWrite { .. } => ("agentWrite", "turn-scoped"),
        DurableAdapterEvent::UsageSnapshot { .. } => ("usage", "turn-scoped"),
        DurableAdapterEvent::TurnSpend { .. } => ("turnSpend", "turn-scoped"),
        DurableAdapterEvent::TerminalReason { .. } => ("terminalReason", "turn-scoped"),
        DurableAdapterEvent::Session { .. } => ("session", "session-scoped"),
        DurableAdapterEvent::Turn { .. } => return None,
    };
    Some((kind, id.to_owned()))
}

fn log_rejection(journal_phase: &'static str, items: &[(&str, String)], error: &JournalError) {
    let sqlite = match error {
        JournalError::Store(error) => error.sqlite_failure_details(),
        _ => None,
    };
    tracing::warn!(
        journal_phase,
        ?error,
        ?sqlite,
        ?items,
        "ACP adapter journal rejected inbound batch"
    );
}

fn map_journal(error: &JournalError) -> PumpJournalError {
    reject(match error {
        JournalError::Store(StoreError::CommitUnknown) => return PumpJournalError::CommitUnknown,
        JournalError::Capacity { .. } | JournalError::Store(StoreError::Capacity { .. }) => {
            JournalRejectReason::Capacity
        }
        JournalError::BatchLimit | JournalError::Store(StoreError::BatchShape) => {
            JournalRejectReason::BatchShape
        }
        JournalError::Closed => JournalRejectReason::Closed,
        JournalError::SequenceExhausted | JournalError::Store(StoreError::CounterExhausted) => {
            JournalRejectReason::CounterExhausted
        }
        JournalError::Deadline => JournalRejectReason::Deadline,
        JournalError::Store(StoreError::Conflict(_)) => JournalRejectReason::Conflict,
        JournalError::Store(StoreError::InvalidTransition(_)) => {
            JournalRejectReason::InvalidTransition
        }
        JournalError::Store(StoreError::TerminalConflict(_)) => {
            JournalRejectReason::TerminalConflict
        }
        JournalError::Store(StoreError::Corrupt(_)) => JournalRejectReason::Corrupt,
        JournalError::Store(StoreError::PayloadTooLarge) => JournalRejectReason::PayloadTooLarge,
        JournalError::Store(StoreError::Database(_)) => JournalRejectReason::Database,
        JournalError::Store(
            StoreError::RewindUnavailable { .. } | StoreError::RepositoryBusy(_),
        ) => JournalRejectReason::Other,
    })
}
