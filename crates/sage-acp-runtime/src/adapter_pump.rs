use std::sync::Arc;

use crate::ProjectionPublisher;
use sage_acp_core::{
    adapter::{AdapterEgress, HarnessAdapter, ResourceMapper},
    transport::{IncrementalFrameDecoder, ReservedQueue},
};
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageServerRequestId},
    intent::{ExternalId, NormalizedPayload},
    lifecycle::{ServerRequestState, TurnState},
    permissions::PermissionIntent,
};
use sage_acp_store::store::AdapterTurnCursor;
use sage_core::limits::LIMITS;

mod auto_resolution;
mod batch_journal;
mod cancel;
mod coalescer;
mod commit;
mod completion;
mod egress;
use egress::queue;
pub(super) use egress::write_idle_egress;
mod error;
mod events;
pub(super) use events::DurableActivityItem;
pub(crate) use events::SessionScope;
pub use events::{DurableAdapterEvent, TurnScope};
mod ingress;
mod normalize;
mod payload;
mod provisional;
mod receipt;
pub(super) mod session_config;
pub(super) mod steer;

pub use batch_journal::AdapterBatchJournal;
pub(crate) use batch_journal::{JournalReceipt, PumpJournalError};
use coalescer::PendingIngress;
pub(crate) use completion::{JOINED_TURN_REFUSED, refused_turn_notice};
pub use error::AdapterPumpError;
pub(crate) use error::NonfatalRefusal;
use payload::hex;
pub use sage_acp_core::host::PumpIntent;
pub use sage_acp_core::host::{ActiveTurnIntent, EgressTransport};

#[cfg(any(test, feature = "fixture"))]
pub use payload::normalized_payload_bytes;

pub struct CompletedPumpParts<A, J, R> {
    pub(super) adapter: A,
    pub(super) journal: J,
    resources: R,
    publisher: Arc<dyn ProjectionPublisher>,
    session_intent: SessionPumpIntent,
    terminal_cursor: AdapterTurnCursor,
    next_synthetic_item: u64,
    pub(super) idle_decoder: IncrementalFrameDecoder,
    pub(super) turn_started: bool,
}

type PumpHandoff<T, P> = Result<T, Box<(P, AdapterPumpError)>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPumpIntent {
    pub binding_digest: [u8; 32],
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub external_session_id: ExternalId,
    pub runtime_epoch: RuntimeEpoch,
}

impl SessionPumpIntent {
    pub(crate) fn session_scope(&self) -> SessionScope {
        SessionScope {
            project_id: self.project_id.clone(),
            chat_id: self.chat_id.clone(),
            session_id: self.session_id.clone(),
            runtime_epoch: self.runtime_epoch,
            binding_digest: hex(&self.binding_digest),
        }
    }

    pub(crate) fn owns(&self, id: &sage_acp_core::adapter::AdapterIdentity) -> bool {
        id.is_exact_session(
            &self.binding_digest,
            self.runtime_epoch,
            &self.session_id,
            &self.external_session_id,
        )
    }

    pub fn bind_turn(self, active_turn: ActiveTurnIntent) -> PumpIntent {
        PumpIntent {
            binding_digest: self.binding_digest,
            project_id: self.project_id,
            chat_id: self.chat_id,
            session_id: self.session_id,
            external_session_id: self.external_session_id,
            runtime_epoch: self.runtime_epoch,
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
    foreground: Option<sage_acp_core::title_admission::ForegroundLease>,
    adapter: A,
    journal: J,
    resources: R,
    publisher: Arc<dyn ProjectionPublisher>,
    intent: PumpIntent,
    decoder: IncrementalFrameDecoder,
    decoder_frame_aligned: bool,
    oversize_event: bool,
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
    withdrawn_permissions: std::collections::VecDeque<SageServerRequestId>,
    pending_steer_request: Option<u64>,
    pending_steer_item: Option<Box<(ExternalId, NormalizedPayload)>>,
    steer_response: Option<bool>,
    next_turn_started: bool,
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
    pending_permissions: Vec<PendingPermission>,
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
        if intent.runtime_epoch == RuntimeEpoch::ZERO || intent.binding_digest == [0; 32] {
            return Err(AdapterPumpError::Intent);
        }
        Ok(AdapterPumpAdmission {
            egress: queue()?,
            pending_permissions: pending_permission_slots()?,
        })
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
        Self {
            foreground: adapter.foreground_turn(),
            adapter,
            journal,
            resources,
            publisher,
            intent,
            decoder: IncrementalFrameDecoder::new(),
            decoder_frame_aligned: true,
            oversize_event: false,
            stdout_preamble: Some(StdoutPreambleWindow::default()),
            egress: admission.egress,
            pending: PendingIngress::new(),
            provisional_turn_deadline_millis: None,
            next_synthetic_item: 0,
            terminal: None,
            durable_turn_cursor: None,
            teardown: false,
            projection_recovery_required: false,
            pending_permissions: admission.pending_permissions,
            withdrawn_permissions: std::collections::VecDeque::new(),
            pending_steer_request: None,
            pending_steer_item: None,
            steer_response: None,
            next_turn_started: false,
        }
    }

    #[cfg(test)]
    fn with_queue(
        adapter: A,
        journal: J,
        resources: R,
        publisher: Arc<dyn ProjectionPublisher>,
        intent: PumpIntent,
        egress: ReservedQueue<AdapterEgress>,
    ) -> Result<Self, AdapterPumpError> {
        if intent.runtime_epoch == RuntimeEpoch::ZERO || intent.binding_digest == [0; 32] {
            return Err(AdapterPumpError::Intent);
        }
        Ok(Self::from_admission(
            adapter,
            journal,
            resources,
            publisher,
            intent,
            AdapterPumpAdmission {
                egress,
                pending_permissions: pending_permission_slots()?,
            },
        ))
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
        match (
            self.pending.deadline_millis(),
            self.provisional_turn_deadline_millis,
        ) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, None) | (None, a) => a,
        }
    }

    fn exact_session(&self, id: &sage_acp_core::adapter::AdapterIdentity) -> bool {
        id.is_exact_session(
            &self.intent.binding_digest,
            self.intent.runtime_epoch,
            &self.intent.session_id,
            &self.intent.external_session_id,
        )
    }

    fn exact_turn(&mut self, id: &sage_acp_core::adapter::AdapterIdentity) -> bool {
        let exact_scope = id.binding_digest == self.intent.binding_digest
            && id.runtime_epoch == self.intent.runtime_epoch
            && id.session_id == self.intent.session_id
            && id.turn_client_message_id.as_ref()
                == Some(&self.intent.active_turn.client_message_id);
        if !exact_scope {
            return false;
        }
        let Some(external_turn_id) = id.turn_id.as_ref() else {
            return false;
        };
        match self.intent.active_turn.external_turn_id.as_ref() {
            Some(expected) => expected == external_turn_id,
            None => {
                self.intent.active_turn.external_turn_id = Some(external_turn_id.clone());
                true
            }
        }
    }

    fn scope(&self) -> TurnScope {
        TurnScope {
            project_id: self.intent.project_id.clone(),
            chat_id: self.intent.chat_id.clone(),
            session_id: self.intent.session_id.clone(),
            runtime_epoch: self.intent.runtime_epoch,
            turn_id: self.intent.active_turn.turn_id.clone(),
            binding_digest: hex(&self.intent.binding_digest),
        }
    }

    fn session_scope(&self) -> SessionScope {
        SessionScope {
            project_id: self.intent.project_id.clone(),
            chat_id: self.intent.chat_id.clone(),
            session_id: self.intent.session_id.clone(),
            runtime_epoch: self.intent.runtime_epoch,
            binding_digest: hex(&self.intent.binding_digest),
        }
    }

    fn ensure_live(&self) -> Result<(), AdapterPumpError> {
        if self.teardown
            || self
                .pending_permissions
                .iter()
                .any(|permission| permission.written)
        {
            Err(AdapterPumpError::TeardownRequired)
        } else {
            Ok(())
        }
    }
}

fn pending_permission_slots() -> Result<Vec<PendingPermission>, AdapterPumpError> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(LIMITS.queues.server_requests_per_session as usize)
        .map_err(|_| AdapterPumpError::BatchCapacity)?;
    Ok(values)
}

#[cfg(test)]
#[path = "adapter_pump/tests.rs"]
mod tests;
