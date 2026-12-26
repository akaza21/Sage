use std::{future::Future, pin::Pin};

use sage_acp_core::{
    AdapterCommand, AdapterEgress, AdapterEvent, AdapterIdentity, AdapterModel,
    AdapterRuntimeError, EgressResolution, HarnessAdapter, IncrementalFrameDecoder, ReservedQueue,
    ResourceMapper,
};
use sage_acp_protocol::{
    contract::{ProjectionRevision, RequiredText},
    intent::{
        CapabilitySnapshotV1, ExternalId, PageCursor,
        session_event::{PendingSessionEvents, SessionScopedEvent},
    },
    scheduler::RuntimeOwner,
};
use sage_acp_store::CompleteActivationCommand;
use sage_core::limits::LIMITS;

use crate::adapter_pump::{ingress::preamble::StdoutPreamble, nothing_queued, with_reply_lane};

mod available_commands;
mod capabilities;
pub use capabilities::intersect as intersect_capabilities;
mod coordinator_journal;
mod egress;
mod ingress;
mod intent;
mod parts;
mod phase;
mod startup_step;

use intent::valid_intent;
use phase::Phase;

pub(super) use available_commands::is_available_commands_update;
pub use coordinator_journal::{
    CoordinatorActivationHandoff, CoordinatorActivationJournal, CoordinatorShutdownHandoff,
};
pub use parts::{IdleActivationParts, StoppedActivationParts};
use sage_acp_core::ActivationMode;
pub(crate) use startup_step::ActivationStartupStep;

#[derive(Clone)]
pub struct ActivationIntent {
    pub binding_digest: [u8; 32],
    pub artifact_digest: String,
    pub owner: RuntimeOwner,
    pub mode: ActivationMode,
    pub curated_ceiling: CapabilitySnapshotV1,
    pub sage_policy: CapabilitySnapshotV1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivatedSession {
    pub binding_digest: [u8; 32],
    pub owner: RuntimeOwner,
    pub external_session_id: ExternalId,
    pub capabilities: CapabilitySnapshotV1,
    pub models: Vec<AdapterModel>,
    pub next_model_cursor: Option<PageCursor>,
}

impl ActivatedSession {
    fn owns(&self, id: &AdapterIdentity) -> bool {
        id.is_exact_session(&self.binding_digest, &self.owner, &self.external_session_id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivationReceipt {
    pub projection_revision: ProjectionRevision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ActivationJournalError {
    #[error("activation was rejected before commit")]
    Rejected,
    #[error("activation commit outcome is unknown")]
    CommitUnknown,
    #[error("activation committed but projection ownership requires bootstrap")]
    BootstrapRequired,
    #[error("activation committed but projection delivery requires recovery")]
    RecoveryRequired,
}

pub trait ActivationJournal: Send {
    fn commit_ready<'a>(
        &'a mut self,
        command: CompleteActivationCommand,
    ) -> Pin<Box<dyn Future<Output = Result<ActivationReceipt, ActivationJournalError>> + Send + 'a>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivationFlush {
    Idle,
    Written,
    RetriedZeroBytes,
    DeliveryUnknown,
}

#[derive(Debug, thiserror::Error)]
pub enum ActivationPumpError {
    #[error("activation intent or adapter completion is stale or foreign")]
    Intent,
    #[error("activation refused the advertised protocol version")]
    RefusedVersion(RequiredText<64>),
    #[error("activation metadata exceeds a frozen count or actual-byte limit")]
    Capacity,
    #[error("activation command is backpressured at its bounded capacity")]
    Backpressure,
    #[error("{0}")]
    Frame(#[from] sage_acp_core::FrameFailure),
    #[error("activation zero-byte retry is exhausted")]
    RetryExhausted,
    #[error("activation is blocked pending authoritative projection bootstrap")]
    BootstrapRequired,
    #[error("activation is blocked pending authoritative projection recovery")]
    RecoveryRequired,
    #[error("activation runtime must be torn down fail closed")]
    TeardownRequired,
    #[error(transparent)]
    Adapter(#[from] AdapterRuntimeError),
    #[error(transparent)]
    Journal(#[from] ActivationJournalError),
}

pub struct ActivationPump<A, J, R> {
    adapter: A,
    journal: J,
    resources: R,
    intent: ActivationIntent,
    decoder: IncrementalFrameDecoder,
    stdout_preamble: StdoutPreamble,
    egress: ReservedQueue<AdapterEgress>,
    phase: Phase,
    initialize_attempts: u8,
    initialization_requests: u64,
    session_attempts: u8,
    capabilities: Option<CapabilitySnapshotV1>,
    models: Vec<AdapterModel>,
    next_model_cursor: Option<PageCursor>,
    ready: Option<ActivatedSession>,
    pending_session: PendingSessionEvents<(AdapterIdentity, SessionScopedEvent)>,
}

impl<A: HarnessAdapter, J: ActivationJournal, R: ResourceMapper> ActivationPump<A, J, R> {
    pub fn new_retained(
        adapter: A,
        journal: J,
        resources: R,
        intent: ActivationIntent,
    ) -> Result<Self, J> {
        let queue = ReservedQueue::new(
            LIMITS.queues.egress_frames as usize,
            LIMITS.queues.egress_bytes as usize,
            LIMITS.queues.egress_control_frames_inside_total as usize,
            LIMITS.queues.egress_control_bytes_inside_total as usize,
        );
        let (true, Ok(queue)) = (valid_intent(&intent), queue) else {
            return Err(journal);
        };
        let decoder = IncrementalFrameDecoder::with_envelope_spec(adapter.envelope_spec());
        Ok(Self {
            adapter,
            journal,
            resources,
            intent,
            decoder,
            stdout_preamble: StdoutPreamble::default(),
            egress: with_reply_lane(queue),
            phase: Phase::Dormant,
            initialize_attempts: 0,
            initialization_requests: 0,
            session_attempts: 0,
            capabilities: None,
            models: Vec::new(),
            next_model_cursor: None,
            ready: None,
            pending_session: PendingSessionEvents::default(),
        })
    }

    pub fn begin(&mut self) -> Result<(), ActivationPumpError> {
        if self.phase != Phase::Dormant {
            return Err(ActivationPumpError::Intent);
        }
        let queued = self.queue_initialize();
        self.closing_on_error(queued)
    }

    pub fn runtime_owner(&self) -> RuntimeOwner {
        self.intent.owner.clone()
    }

    pub fn force_teardown(&mut self) {
        self.fail_closed();
    }

    pub fn teardown_required(&self) -> bool {
        matches!(self.phase, Phase::Teardown(_))
    }

    pub fn completion_ready(&self) -> bool {
        self.phase == Phase::Ready
            && self.ready.is_some()
            && self.decoder.is_frame_aligned()
            && nothing_queued(&self.egress)
    }

    pub(crate) fn startup_step(&self) -> ActivationStartupStep {
        self.phase.startup_step(&self.intent.mode)
    }

    pub fn try_into_idle_parts(mut self) -> Result<IdleActivationParts<A, J, R>, Box<Self>> {
        let complete = self.completion_ready();
        let Some(session) = self.ready.take_if(|_| complete) else {
            return Err(Box::new(self));
        };
        let mut pending = PendingSessionEvents::default();
        for (id, event) in self.pending_session.take() {
            if session.owns(&id) {
                pending.push(event);
            }
        }
        Ok(
            IdleActivationParts::new(self.adapter, self.journal, self.resources, session)
                .with_pending_session_events(pending),
        )
    }

    pub fn try_into_stopped_parts(self) -> Result<StoppedActivationParts<A, J, R>, Box<Self>> {
        if self.ensure_live().is_ok() {
            return Err(Box::new(self));
        }
        Ok(StoppedActivationParts {
            adapter: self.adapter,
            journal: self.journal,
            resources: self.resources,
        })
    }

    fn ensure_live(&self) -> Result<(), ActivationPumpError> {
        match self.phase {
            Phase::Teardown(_) => Err(ActivationPumpError::TeardownRequired),
            Phase::RecoveryRequired => Err(ActivationPumpError::RecoveryRequired),
            _ => Ok(()),
        }
    }

    fn queue_initialize(&mut self) -> Result<(), ActivationPumpError> {
        self.initialize_attempts = self
            .initialize_attempts
            .checked_add(1)
            .ok_or(ActivationPumpError::RetryExhausted)?;
        let value = self.adapter.command(AdapterCommand::Initialize)?;
        self.enqueue_initialization(value)?;
        self.phase = Phase::InitializeQueued;
        Ok(())
    }

    fn queue_session(&mut self) -> Result<(), ActivationPumpError> {
        self.session_attempts = self
            .session_attempts
            .checked_add(1)
            .ok_or(ActivationPumpError::RetryExhausted)?;
        let command = match &self.intent.mode {
            ActivationMode::New { native_root, model } => AdapterCommand::NewSession {
                native_root: native_root.clone(),
                model: model.clone(),
            },
            ActivationMode::Resume { .. } if self.cannot_resume() => {
                return Err(AdapterRuntimeError::SessionNotFound.into());
            }
            ActivationMode::Resume {
                external_session_id,
                native_root,
                model,
                ..
            } => AdapterCommand::ResumeSession {
                external_session_id: external_session_id.clone(),
                native_root: native_root.clone(),
                model: model.clone(),
            },
            ActivationMode::Load {
                external_session_id,
            } => AdapterCommand::LoadSession {
                external_session_id: external_session_id.clone(),
            },
        };
        let value = self.adapter.command(command)?;
        self.enqueue(value)?;
        self.phase = Phase::SessionQueued;
        Ok(())
    }

    fn cannot_resume(&self) -> bool {
        let agreed = self.capabilities.as_ref();
        agreed.is_some_and(|agreed| !agreed.resume_session)
    }

    fn closing_on_error<T>(
        &mut self,
        result: Result<T, ActivationPumpError>,
    ) -> Result<T, ActivationPumpError> {
        result.inspect_err(|error| {
            if !matches!(
                error,
                ActivationPumpError::BootstrapRequired | ActivationPumpError::RecoveryRequired
            ) {
                self.fail_closed();
            }
        })
    }

    fn fail_closed(&mut self) {
        self.fail_closed_at(self.startup_step());
    }

    fn fail_closed_at(&mut self, step: ActivationStartupStep) {
        if !matches!(self.phase, Phase::Teardown(_)) {
            self.phase = Phase::Teardown(step);
        }
        self.ready = None;
    }
}
