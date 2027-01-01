use std::collections::HashMap;
use std::sync::Arc;

use sage_acp_protocol::{
    contract::{EntityRevision, ProjectionRevision, SageItemId},
    lifecycle::ServerRequestState,
};
use sage_acp_store::{
    CommittedStreamText, CommittedStreamTextKind, RequestStateCommand, StoreCommit, StoreError,
    StoreMutation, StoreMutationResult,
};

use super::{
    StreamTextDelta, StreamTextDeltaKind,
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

const MAX_STREAM_DELTA_BYTES: usize = 16_384;
const MAX_TRACKED_STREAM_ITEMS: usize = 256;

pub struct SqliteAdapterBatchJournal {
    handle: JournalHandle,
    intent: PumpIntent,
    clock: Arc<dyn DriverClock>,
    last_streamed_text: HashMap<SageItemId, (EntityRevision, String)>,
}

impl SqliteAdapterBatchJournal {
    pub fn new(handle: JournalHandle, intent: PumpIntent) -> Self {
        Self {
            handle,
            intent,
            clock: Arc::new(SystemDriverClock),
            last_streamed_text: HashMap::new(),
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

    fn extract_stream_deltas(
        &mut self,
        projection_revision: ProjectionRevision,
        updates: Vec<CommittedStreamText>,
        store_text_delta_only: bool,
        is_terminal: bool,
    ) -> (Vec<StreamTextDelta>, bool) {
        if is_terminal {
            self.last_streamed_text.clear();
            return (Vec::new(), false);
        }
        if updates.is_empty() {
            return (Vec::new(), false);
        }
        let mut deltas = Vec::new();
        let mut all_valid_deltas = store_text_delta_only;
        for update in updates {
            let emitted = match self.last_streamed_text.get(&update.item_id) {
                Some((prev_rev, prev_text))
                    if update.item_revision > *prev_rev
                        && update.full_text.len() > prev_text.len() =>
                {
                    if let Some(suffix) = update.full_text.strip_prefix(prev_text.as_str())
                        && !suffix.is_empty()
                        && suffix.len() <= MAX_STREAM_DELTA_BYTES
                        && let Ok(base_byte_len) = u32::try_from(prev_text.len())
                    {
                        deltas.push(StreamTextDelta {
                            project_id: self.intent.owner.project_id.clone(),
                            chat_id: self.intent.owner.chat_id.clone(),
                            turn_id: update.turn_id,
                            item_id: update.item_id.clone(),
                            kind: match update.kind {
                                CommittedStreamTextKind::AssistantText => {
                                    StreamTextDeltaKind::AssistantText
                                }
                                CommittedStreamTextKind::ThoughtSummary => {
                                    StreamTextDeltaKind::ThoughtSummary
                                }
                            },
                            base_revision: *prev_rev,
                            item_revision: update.item_revision,
                            projection_revision,
                            base_byte_len: Some(base_byte_len),
                            delta_text: suffix.to_owned(),
                        });
                        true
                    } else {
                        false
                    }
                }
                _ => false,
            };
            if !emitted {
                all_valid_deltas = false;
            }
            if self.last_streamed_text.len() >= MAX_TRACKED_STREAM_ITEMS
                && !self.last_streamed_text.contains_key(&update.item_id)
            {
                self.last_streamed_text.clear();
                all_valid_deltas = false;
            }
            self.last_streamed_text
                .insert(update.item_id, (update.item_revision, update.full_text));
        }
        if !all_valid_deltas {
            deltas.clear();
        }
        let text_delta_only = all_valid_deltas && !deltas.is_empty();
        (deltas, text_delta_only)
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
        let Ok([StoreMutationResult::AdapterBatch(mut result)]) =
            <[_; 1]>::try_from(committed.results)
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
        let is_terminal = result.turn_cursor().state().is_terminal();
        let stream_delta_updates = std::mem::take(&mut result.stream_delta_updates);
        let (stream_deltas, text_delta_only) = self.extract_stream_deltas(
            projection_revision,
            stream_delta_updates,
            result.text_delta_only && applied && !is_terminal,
            is_terminal,
        );
        Ok(
            JournalReceipt::committed(projection_revision, result.into_turn_cursor())
                .with_child_projection_epoch(child_projection_epoch)
                .with_applied(applied)
                .with_stream_deltas(stream_deltas, text_delta_only),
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
        self.last_streamed_text.clear();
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
