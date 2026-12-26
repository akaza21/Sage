use std::{
    collections::{HashSet, VecDeque},
    sync::Arc,
};

use crate::ProjectionPublisher;
use sage_acp_core::{
    AdapterEgress, HarnessAdapter, IncrementalFrameDecoder, ReservedQueue, ResourceMapper,
};
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageServerRequestId},
    intent::ExternalId,
    lifecycle::{ServerRequestState, TurnState},
    permissions::PermissionIntent,
    scheduler::RuntimeOwner,
};
use sage_acp_store::AdapterTurnCursor;

mod batch_journal;
mod cancel;
mod coalescer;
mod commit;
mod completion;
mod egress;
use egress::queue;
pub(super) use egress::write_idle_egress;
pub(super) use egress::{ReplyRefused, nothing_queued, queue_reply, with_reply_lane};
mod error;
mod events;
pub use events::{DurableActivityItem, DurableAdapterEvent, SessionScope, TurnScope};
pub(crate) mod ingress;
mod normalize;
mod payload;
mod payload_degrade;
mod permission_resolve;
mod provisional;
mod receipt;
pub(super) mod session_config;
pub(super) mod steer;

pub use batch_journal::{
    AdapterBatchJournal, JournalReceipt, JournalRejectReason, PumpJournalError,
};
use coalescer::PendingIngress;
pub(crate) use completion::{JOINED_TURN_REFUSED, refused_turn_notice};
pub use error::{AdapterPumpError, NonfatalRefusal, TeardownReason};
use payload::hex;
use sage_acp_core::PumpIntent;
use sage_acp_core::{ActiveTurnIntent, EgressTransport};
use steer::SteeredItems;

pub struct CompletedPumpParts<A, J, R> {
    pub(crate) adapter: A,
    pub(super) journal: J,
    resources: R,
    publisher: Arc<dyn ProjectionPublisher>,
    session_intent: SessionPumpIntent,
    terminal_cursor: AdapterTurnCursor,
    next_synthetic_item: u64,
    pub(crate) idle_decoder: IncrementalFrameDecoder,
    pub(super) turn_started: bool,
    started_child_turns: HashSet<ExternalId>,
}

const STARTED_CHILD_TURNS: usize = 64;

type PumpHandoff<T, P> = Result<T, Box<(P, AdapterPumpError)>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPumpIntent {
    pub binding_digest: [u8; 32],
    pub owner: RuntimeOwner,
    pub external_session_id: ExternalId,
}

impl SessionPumpIntent {
    pub(crate) fn session_scope(&self) -> SessionScope {
        SessionScope {
            owner: self.owner.clone(),
            binding_digest: hex(&self.binding_digest),
        }
    }

    pub(crate) fn owns(&self, id: &sage_acp_core::AdapterIdentity) -> bool {
        id.is_exact_session(&self.binding_digest, &self.owner, &self.external_session_id)
    }

    pub fn bind_turn(self, active_turn: ActiveTurnIntent) -> PumpIntent {
        PumpIntent {
            binding_digest: self.binding_digest,
            owner: self.owner,
            external_session_id: self.external_session_id,
            active_turn,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueDisposition {
    Queued,
    Deferred,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlushDisposition {
    Idle,
    Written,
    ZeroBytes,
    DeliveryUnknown,
}

pub struct AdapterPump<A, J, R> {
    foreground: Option<sage_acp_core::ForegroundLease>,
    pub(crate) adapter: A,
    journal: J,
    resources: R,
    publisher: Arc<dyn ProjectionPublisher>,
    intent: PumpIntent,
    decoder: IncrementalFrameDecoder,
    stdout_preamble: Option<StdoutPreambleWindow>,
    egress: ReservedQueue<AdapterEgress>,
    pending: PendingIngress,
    provisional_turn_deadline_millis: Option<i64>,
    next_synthetic_item: u64,
    terminal: Option<TurnState>,
    durable_turn_cursor: Option<AdapterTurnCursor>,
    teardown: bool,
    projection_recovery_required: bool,
    pending_permissions: Vec<PendingPermission>,
    withdrawn_permissions: VecDeque<SageServerRequestId>,
    pending_steer_request: Option<u64>,
    pending_steer_items: Option<SteeredItems>,
    waiting_steers: Vec<(u64, SteeredItems)>,
    steer_response: Option<bool>,
    next_turn_started: bool,
    command_files: normalize::CommandFiles,
}

const STDOUT_PREAMBLE_MAX_LINES: u32 = 16;
const STDOUT_PREAMBLE_MAX_BYTES: usize = 8_192;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct StdoutPreambleWindow {
    lines: u32,
    bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingPermission {
    intent: PermissionIntent,
    written: bool,
    settles_as: Option<ServerRequestState>,
    auto_resolve_at_millis: Option<i64>,
}

pub(crate) struct AdapterPumpAdmission {
    egress: ReservedQueue<AdapterEgress>,
}

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    #[cfg(any(test, feature = "test-support"))]
    pub fn new(
        adapter: A,
        journal: J,
        resources: R,
        publisher: Arc<dyn ProjectionPublisher>,
        intent: PumpIntent,
    ) -> Result<Self, AdapterPumpError> {
        let admission = Self::admit(&intent)?;
        Ok(Self::from_admission(
            adapter, journal, resources, publisher, intent, admission,
        ))
    }

    pub(crate) fn admit(intent: &PumpIntent) -> Result<AdapterPumpAdmission, AdapterPumpError> {
        if intent.owner.runtime_epoch == RuntimeEpoch::ZERO || intent.binding_digest == [0; 32] {
            return Err(AdapterPumpError::Intent);
        }
        Ok(AdapterPumpAdmission { egress: queue()? })
    }

    pub(crate) fn from_admission(
        mut adapter: A,
        journal: J,
        resources: R,
        publisher: Arc<dyn ProjectionPublisher>,
        intent: PumpIntent,
        admission: AdapterPumpAdmission,
    ) -> Self {
        adapter.finish_model_config_hydration();
        let decoder = IncrementalFrameDecoder::with_envelope_spec(adapter.envelope_spec());
        Self {
            foreground: adapter.foreground_turn(),
            adapter,
            journal,
            resources,
            publisher,
            intent,
            decoder,
            stdout_preamble: Some(StdoutPreambleWindow::default()),
            egress: admission.egress,
            pending: PendingIngress::default(),
            provisional_turn_deadline_millis: None,
            next_synthetic_item: 0,
            terminal: None,
            durable_turn_cursor: None,
            teardown: false,
            projection_recovery_required: false,
            pending_permissions: Vec::new(),
            withdrawn_permissions: VecDeque::new(),
            pending_steer_request: None,
            pending_steer_items: None,
            waiting_steers: Vec::new(),
            steer_response: None,
            next_turn_started: false,
            command_files: normalize::CommandFiles::default(),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn teardown_required(&self) -> bool {
        self.teardown
    }

    pub(crate) fn latest_durable_turn_cursor(&self) -> Option<&AdapterTurnCursor> {
        self.durable_turn_cursor.as_ref()
    }

    pub(crate) fn next_turn_started(&self) -> bool {
        self.next_turn_started
    }

    pub(crate) fn next_deferred_flush_deadline_millis(&self) -> Option<i64> {
        [
            self.pending.deadline_millis(),
            self.provisional_turn_deadline_millis,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn exact_session(&self, id: &sage_acp_core::AdapterIdentity) -> bool {
        id.is_exact_session(
            &self.intent.binding_digest,
            &self.intent.owner,
            &self.intent.external_session_id,
        )
    }

    fn exact_turn(&mut self, id: &sage_acp_core::AdapterIdentity) -> bool {
        let exact_scope = id.binding_digest == self.intent.binding_digest
            && id.runtime_epoch == self.intent.owner.runtime_epoch
            && id.session_id == self.intent.owner.session_id
            && id.turn_client_message_id.as_ref()
                == Some(&self.intent.active_turn.client_message_id);
        match &id.turn_id {
            Some(turn_id) if exact_scope => {
                let active = &mut self.intent.active_turn.external_turn_id;
                active.get_or_insert_with(|| turn_id.clone()) == turn_id
            }
            _ => false,
        }
    }

    fn scope(&self) -> TurnScope {
        TurnScope {
            owner: self.intent.owner.clone(),
            turn_id: self.intent.active_turn.turn_id.clone(),
            binding_digest: hex(&self.intent.binding_digest),
        }
    }

    fn session_scope(&self) -> SessionScope {
        SessionScope {
            owner: self.intent.owner.clone(),
            binding_digest: hex(&self.intent.binding_digest),
        }
    }

    fn ensure_live(&self) -> Result<(), AdapterPumpError> {
        if self.teardown
            || self
                .pending_permissions
                .iter()
                .any(|pending| pending.written)
        {
            return Err(AdapterPumpError::TeardownRequired(
                TeardownReason::AlreadyTearingDown,
            ));
        }
        Ok(())
    }

    /// Stops the pump for good: what is still unsaved is dropped and every
    /// later call is refused.
    fn fail(&mut self, error: impl Into<AdapterPumpError>) -> AdapterPumpError {
        self.pending.clear();
        self.teardown = true;
        error.into()
    }

    fn tear_down(&mut self, reason: TeardownReason) -> AdapterPumpError {
        self.fail(AdapterPumpError::TeardownRequired(reason))
    }

    fn fail_journal(&mut self, error: PumpJournalError) -> AdapterPumpError {
        match error {
            PumpJournalError::Rejected(reason) => {
                self.tear_down(TeardownReason::JournalRejected(reason))
            }
            PumpJournalError::CommitUnknown => self.fail(error),
        }
    }
}
