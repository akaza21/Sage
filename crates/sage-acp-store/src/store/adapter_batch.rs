use rusqlite::Transaction;

use sage_acp_core::ActivityRole;
use sage_acp_protocol::{
    contract::{EntityRevision, ProjectionRevision, RequiredText, SageTurnId},
    intent::{ActivityProvenanceV1, ExternalId},
    lifecycle::{ActivityLifecycle, DeliveryState, TurnState, TurnTerminalReason},
    permissions::PermissionIntent,
    scheduler::RuntimeOwner,
};

use super::snapshots::FilePairCommand;
use super::{ItemIngressCommand, MutationDisposition, RequestStateCommand, StoreError};

pub(crate) mod activity_item;
pub(crate) mod child_coalesce;
pub(crate) mod child_threads;
pub(crate) mod file_pairs;
pub(crate) mod scope;
pub(crate) mod stream_delta;
pub(crate) mod terminal_reason;
pub(crate) mod turns;
pub(crate) mod usage;

pub use stream_delta::{CommittedStreamText, CommittedStreamTextKind};
pub(crate) use terminal_reason::TurnTerminalReasonCommand;
pub(crate) use usage::TurnSpendCommand;
pub(crate) use usage::collect_provider_turn_spends;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterStoreOwner {
    pub owner: RuntimeOwner,
    pub turn_id: SageTurnId,
    pub binding_digest: String,
    pub external_session_id: ExternalId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterActivityItemCommand {
    pub external_activity_id: ExternalId,
    pub activity_kind: RequiredText<128>,
    pub parent_external_activity_id: Option<ExternalId>,
    pub parent_external_item_id: ExternalId,
    pub role: ActivityRole,
    pub activity_lifecycle: ActivityLifecycle,
    pub depth: u8,
    pub observed_sequence: u64,
    pub provenance: ActivityProvenanceV1,
    pub provenance_digest: String,
    pub item: ItemIngressCommand,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnUsageSnapshotCommand {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub context_window: Option<u32>,
    pub now_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildLiveItemCommand {
    pub child_thread_id: ExternalId,
    pub child_turn_id: ExternalId,
    pub item_id: ExternalId,
    pub role: Option<sage_acp_protocol::codex_protocol::ChildTextRole>,
    pub lifecycle: sage_acp_protocol::lifecycle::ItemLifecycle,
    pub tool_state: Option<sage_acp_protocol::lifecycle::ToolState>,
    pub payload: sage_acp_protocol::intent::NormalizedPayload,
    pub now_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdapterInboundEvent {
    Turn {
        state: TurnState,
        native_turn_id: Option<ExternalId>,
        now_millis: i64,
    },
    Item(ItemIngressCommand),
    ChildThreadItem {
        item: ItemIngressCommand,
        child_thread_id: ExternalId,
    },
    ChildLiveItem(ChildLiveItemCommand),
    ChildTurnStatus {
        child_thread_id: ExternalId,
        child_turn_id: ExternalId,
        status: TurnState,
        now_millis: i64,
    },
    UsageSnapshot(TurnUsageSnapshotCommand),
    TurnSpend(TurnSpendCommand),
    TerminalReason(TurnTerminalReasonCommand),
    /// Bounded old/new bytes for the `FileChangeDiff` item with the same
    /// owner and external key. Applied in the same transaction as its item.
    FilePair(FilePairCommand),
    /// The bytes a finished agent file change left in this Turn.
    AgentWrite {
        resource: sage_acp_protocol::intent::SafeResourceRef,
        /// None: the bytes went unread (over a bound), so the write is
        /// unverified and a file rewind over it refuses.
        digest: Option<[u8; 32]>,
        now_millis: i64,
    },
    ActivityItem(Box<AdapterActivityItemCommand>),
    PermissionRequest {
        intent: PermissionIntent,
        now_millis: i64,
    },
    PermissionResolved(RequestStateCommand),
    /// Session-scoped fact; owned by the session and epoch, not the Turn.
    Session(super::SessionEventCommand),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterInboundBatchCommand {
    owner: AdapterStoreOwner,
    actual_bytes: usize,
    retained_bytes: usize,
    events: Vec<AdapterInboundEvent>,
}

/// Store-minted cursor proving the exact durable Turn outcome of one adapter
/// batch. Private fields prevent production runtime code from forging proof.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterTurnCursor {
    turn_id: SageTurnId,
    state: TurnState,
    delivery_state: DeliveryState,
    revision: EntityRevision,
    projection_revision: ProjectionRevision,
}

impl AdapterTurnCursor {
    pub fn turn_id(&self) -> &SageTurnId {
        &self.turn_id
    }

    pub fn state(&self) -> TurnState {
        self.state
    }

    pub fn delivery_state(&self) -> DeliveryState {
        self.delivery_state
    }

    pub fn revision(&self) -> EntityRevision {
        self.revision
    }

    pub fn projection_revision(&self) -> ProjectionRevision {
        self.projection_revision
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn test_only(
        turn_id: SageTurnId,
        state: TurnState,
        delivery_state: DeliveryState,
        revision: EntityRevision,
        projection_revision: ProjectionRevision,
    ) -> Self {
        Self {
            turn_id,
            state,
            delivery_state,
            revision,
            projection_revision,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterBatchMutation {
    pub projection_revision: ProjectionRevision,
    pub disposition: MutationDisposition,
    turn_cursor: AdapterTurnCursor,
    /// The chat's child projection epoch when this batch advanced it.
    pub child_projection_epoch: Option<u64>,
    /// Committed streaming text/thought updates captured without extra SQLite reads.
    pub stream_delta_updates: Vec<CommittedStreamText>,
    /// True iff every applied mutation in this batch was an in-place streaming update
    /// to an existing primary `Text` or `ThoughtSummary` item on a non-terminal turn.
    pub text_delta_only: bool,
}

impl AdapterBatchMutation {
    pub fn turn_cursor(&self) -> &AdapterTurnCursor {
        &self.turn_cursor
    }

    pub fn into_turn_cursor(self) -> AdapterTurnCursor {
        self.turn_cursor
    }
}

impl AdapterInboundBatchCommand {
    pub fn new(
        owner: AdapterStoreOwner,
        actual_bytes: usize,
        retained_bytes: usize,
        events: Vec<AdapterInboundEvent>,
    ) -> Result<Self, StoreError> {
        let command = Self {
            owner,
            actual_bytes,
            retained_bytes,
            events,
        };
        scope::preflight(&command)?;
        Ok(command)
    }

    pub fn retained_bytes(&self) -> usize {
        self.retained_bytes
    }

    pub fn owner(&self) -> &AdapterStoreOwner {
        &self.owner
    }

    pub fn events(&self) -> &[AdapterInboundEvent] {
        &self.events
    }

    pub fn ends_turn(&self) -> bool {
        self.events.iter().any(
            |event| matches!(event, AdapterInboundEvent::Turn { state, .. } if state.is_terminal()),
        )
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn apply_adapter_inbound_batch(
    connection: &mut rusqlite::Connection,
    command: AdapterInboundBatchCommand,
) -> Result<AdapterBatchMutation, StoreError> {
    apply_adapter_inbound_batch_ref(connection, &command)
}

pub(super) fn apply_adapter_inbound_batch_ref(
    connection: &mut rusqlite::Connection,
    command: &AdapterInboundBatchCommand,
) -> Result<AdapterBatchMutation, StoreError> {
    scope::preflight(command)?;
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let result = apply_adapter_inbound_batch_in(&transaction, command)?;
    super::facts::commit(transaction)?;
    Ok(result)
}

pub(super) fn apply_adapter_inbound_batch_in(
    transaction: &Transaction<'_>,
    command: &AdapterInboundBatchCommand,
) -> Result<AdapterBatchMutation, StoreError> {
    scope::preflight(command)?;
    scope::verify_owner(transaction, &command.owner)?;
    let initial = scope::current_projection(transaction, &command.owner)?;
    let child_epoch = || {
        super::child_transcript::child_projection_epoch(
            transaction,
            command.owner.owner.project_id.as_str(),
            command.owner.owner.chat_id.as_str(),
        )
    };
    let has_child_changes = command.events.iter().any(|event| {
        matches!(
            event,
            AdapterInboundEvent::ChildLiveItem(_) | AdapterInboundEvent::ChildTurnStatus { .. }
        )
    });
    let initial_child_epoch = if has_child_changes {
        Some(child_epoch()?)
    } else {
        None
    };
    let user_cancelled = terminal_reason::contains_user_cancel_terminal(&command.events)
        && scope::has_durable_user_cancel_intent(transaction, &command.owner)?;
    let mut capture = stream_delta::StreamDeltaCapture::for_batch(
        command.owner.owner.chat_id.as_str(),
        command.events.len(),
        user_cancelled,
    );
    let mut applied =
        file_pairs::apply_events(transaction, &command.owner, &command.events, &mut capture)?;
    let turn_cursor = turns::cursor(transaction, &command.owner)?;
    if user_cancelled && terminal_reason::user_cancel_terminal(turn_cursor.state()) {
        applied |= terminal_reason::apply(
            transaction,
            &command.owner,
            &TurnTerminalReasonCommand {
                reason: TurnTerminalReason::CancelledByUser,
                message: None,
                remediation: None,
                resets_at_ms: None,
                now_millis: terminal_reason::stopped_turn_now_millis(&command.events),
            },
        )?;
    }
    let projection = turn_cursor.projection_revision();
    let child_projection_epoch = match initial_child_epoch {
        Some(before) => Some(child_epoch()?).filter(|after| *after != before),
        None => None,
    };
    let batch_applied = applied || projection != initial;
    let (stream_delta_updates, text_delta_only) =
        capture.finish(batch_applied, turn_cursor.state().is_terminal());
    Ok(AdapterBatchMutation {
        projection_revision: projection,
        disposition: if batch_applied {
            MutationDisposition::Applied
        } else {
            MutationDisposition::Duplicate
        },
        turn_cursor,
        child_projection_epoch,
        stream_delta_updates,
        text_delta_only,
    })
}

fn apply_event(
    transaction: &Transaction<'_>,
    owner: &AdapterStoreOwner,
    event: &AdapterInboundEvent,
    capture: &mut stream_delta::StreamDeltaCapture,
) -> Result<bool, StoreError> {
    if !matches!(event, AdapterInboundEvent::Item(_)) {
        capture.mark_non_delta();
    }
    match event {
        AdapterInboundEvent::Turn {
            native_turn_id,
            state,
            now_millis,
        } => {
            if let Some(native_turn_id) = native_turn_id {
                super::rewind::record_native_turn(transaction, owner, native_turn_id, *now_millis)?;
            }
            Ok(
                turns::apply(transaction, owner, *state, *now_millis)?.disposition
                    == MutationDisposition::Applied,
            )
        }
        AdapterInboundEvent::Item(command) => {
            scope::verify_item_scope(owner, command)?;
            if matches!(
                command.payload,
                sage_acp_protocol::intent::NormalizedPayload::FileChangeDiff { .. }
            ) {
                capture.mark_non_delta();
                return super::snapshots::apply_summary_in(transaction, command);
            }
            let mutation = super::item_ingress::apply_item_ingress_in(transaction, command)?;
            capture.record_item(command, &mutation);
            Ok(mutation.entity.disposition == MutationDisposition::Applied)
        }
        AdapterInboundEvent::ChildThreadItem {
            item,
            child_thread_id,
        } => child_threads::apply(transaction, owner, item, child_thread_id),
        AdapterInboundEvent::ChildLiveItem(command) => {
            super::child_transcript::persist_live_item_in(transaction, owner, command)
        }
        AdapterInboundEvent::ChildTurnStatus {
            child_thread_id,
            child_turn_id,
            status,
            now_millis,
        } => super::child_transcript::persist_turn_status_in(
            transaction,
            owner,
            child_thread_id,
            child_turn_id,
            *status,
            *now_millis,
        ),
        AdapterInboundEvent::UsageSnapshot(command) => usage::apply(transaction, owner, command),
        AdapterInboundEvent::TurnSpend(_) => Ok(false),
        AdapterInboundEvent::TerminalReason(command) => {
            terminal_reason::apply(transaction, owner, command)
        }
        AdapterInboundEvent::FilePair(_) => Err(StoreError::BatchShape),
        AdapterInboundEvent::AgentWrite {
            resource,
            digest,
            now_millis,
        } => {
            super::agent_writes::record(transaction, owner, resource, digest.as_ref(), *now_millis)
        }
        event @ AdapterInboundEvent::ActivityItem(_) => {
            activity_item::apply(transaction, owner, event)
        }
        AdapterInboundEvent::PermissionRequest { intent, now_millis } => {
            scope::verify_permission_scope(owner, intent)?;
            let received =
                super::requests::receive_permission_request_in(transaction, intent, *now_millis)?;
            Ok(received.disposition == MutationDisposition::Applied)
        }
        AdapterInboundEvent::Session(command) => {
            super::session_surface::apply_in(transaction, owner, command)
        }
        AdapterInboundEvent::PermissionResolved(command) => {
            scope::verify_scope(
                owner,
                command,
                command.owner.runtime_epoch,
                "adapterPermissionOwner",
            )?;
            let resolved =
                super::request_terminal::apply_harness_resolution_in(transaction, command)?;
            Ok(resolved.disposition == MutationDisposition::Applied)
        }
    }
}
