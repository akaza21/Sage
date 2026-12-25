use super::ZeroProofOf;
use crate::CoordinatorActivationJournal;
use std::sync::Arc;

use crate::{
    ActiveDispatch, AdapterPump, AdapterPumpError, CoordinatorActivationHandoff,
    IdleActivationParts, JournalHandle, PrepareRecovery, ProjectIntentAuthority,
    ProjectionPublisher, RecoveryActivationParts, SendCoordinator, SessionPumpIntent,
    SqliteAdapterBatchJournal, TeardownActivationParts,
};
use sage_acp_core::IncrementalFrameDecoder;
use sage_acp_core::{ActiveTurnIntent, HarnessAdapter};
use sage_acp_protocol::scheduler::RuntimeOwner;

use super::{
    ActivationDriverError, DriverClock, DriverError, HarnessProcess, PreparedDriverTurn,
    ProcessAdapterDriver, live_worker::RetainedRecoveryGuard,
};

pub struct ActivationRebindFailure<D> {
    pub driver: D,
    pub error: ActivationDriverError,
}

pub(super) type ActivationDriverHandoff<Handoff, D> =
    Result<Handoff, Box<ActivationRebindFailure<D>>>;

pub struct CompletedActivationDriverParts<H: HarnessProcess, J = CoordinatorActivationJournal> {
    pub parts: IdleActivationParts<H::Adapter, J, H::Resources>,
    pub idle_decoder: IncrementalFrameDecoder,
    pub transport: H::Input,
    pub control: H::Tree,
    pub owner: RuntimeOwner,
    pub clock: Arc<dyn DriverClock>,
}

mod idle_diagnostic;
mod idle_stdout;
mod prepare;

pub struct PreparedActivationTurn<H: HarnessProcess> {
    pub parts: CompletedActivationDriverParts<H>,
    pub dispatch: ActiveDispatch,
    pub active_turn: ActiveTurnIntent,
}

#[derive(Debug, thiserror::Error)]
pub enum FirstTurnBindError {
    #[error("adapter pump could not bind first Turn: {0}")]
    Pump(AdapterPumpError),
    #[error("activation journal handoff is incomplete")]
    ActivationJournal,
    #[error("activation coordinator handoff is not ready: {0:?}")]
    ActivationState(CoordinatorActivationHandoff),
    #[error("process adapter driver could not admit first Turn: {0:?}")]
    Driver(DriverError),
}

pub struct FirstTurnBindFailure<H: HarnessProcess> {
    pub error: FirstTurnBindError,
    pub(crate) retained: RetainedRecoveryGuard<H>,
}

impl<H: HarnessProcess> FirstTurnBindFailure<H> {
    pub(crate) fn retained(
        phase: &'static str,
        prepared: PreparedActivationTurn<H>,
        error: FirstTurnBindError,
    ) -> Box<Self> {
        Box::new(Self {
            error,
            retained: RetainedRecoveryGuard::from_activation(
                phase,
                prepared.parts,
                Some(PrepareRecovery::Committed(Box::new(prepared.dispatch))),
            ),
        })
    }
}

pub(super) type FirstTurnDriverResult<H> =
    Result<PreparedDriverTurn<H>, Box<FirstTurnBindFailure<H>>>;

impl<H: HarnessProcess> PreparedActivationTurn<H> {
    fn bind_driver_for(
        self,
        journal: JournalHandle,
        publisher: Arc<dyn ProjectionPublisher>,
        started_by_harness: bool,
    ) -> FirstTurnDriverResult<H> {
        if started_by_harness != self.parts.parts.turn_started()
            || !(started_by_harness || self.parts.ready_to_bind())
            || (self.parts.parts.adapter.config_pending()
                && !(started_by_harness
                    && self.parts.parts.adapter.harness_turn_authority()
                        == Some(sage_acp_core::HarnessTurnAuthority::Questions)))
        {
            return Err(FirstTurnBindFailure::retained(
                "bind-precondition",
                self,
                FirstTurnBindError::Pump(AdapterPumpError::Intent),
            ));
        }
        let session = self.parts.parts.session();
        let pump_intent = SessionPumpIntent {
            binding_digest: session.binding_digest,
            owner: session.owner.clone(),
            external_session_id: session.external_session_id.clone(),
        }
        .bind_turn(self.active_turn.clone());
        let pump_admission =
            match AdapterPump::<H::Adapter, SqliteAdapterBatchJournal, H::Resources>::admit(
                &pump_intent,
            ) {
                Ok(admission) => admission,
                Err(error) => {
                    let error = FirstTurnBindError::Pump(error);
                    return Err(FirstTurnBindFailure::retained(
                        "bind-pump-admit",
                        self,
                        error,
                    ));
                }
            };
        let activation_journal = self.parts.parts.journal();
        match activation_journal.handoff() {
            Some(CoordinatorActivationHandoff::Ready) => {}
            Some(handoff) => {
                let error = FirstTurnBindError::ActivationState(handoff);
                return Err(FirstTurnBindFailure::retained(
                    "bind-activation-state",
                    self,
                    error,
                ));
            }
            None => {
                return Err(FirstTurnBindFailure::retained(
                    "bind-activation-journal",
                    self,
                    FirstTurnBindError::ActivationJournal,
                ));
            }
        }
        let lease = activation_journal.lease();
        let driver_admission = match ProcessAdapterDriver::<H>::admit(lease, &self.parts.owner) {
            Ok(admission) => admission,
            Err(error) => {
                let error = FirstTurnBindError::Driver(error);
                return Err(FirstTurnBindFailure::retained(
                    "bind-driver-admit",
                    self,
                    error,
                ));
            }
        };
        let PreparedActivationTurn {
            parts, dispatch, ..
        } = self;
        let CompletedActivationDriverParts {
            mut parts,
            idle_decoder,
            transport,
            control,
            owner,
            clock,
        } = parts;
        let pending_session_events = parts.take_pending_session_events();
        let (adapter, activation_journal, resources, _) = parts.into_parts();
        let lease = activation_journal.into_lease();
        let adapter_journal = SqliteAdapterBatchJournal::new(journal, pump_intent.clone());
        let mut pump = AdapterPump::from_admission(
            adapter,
            adapter_journal,
            resources,
            publisher,
            pump_intent,
            pump_admission,
        );
        pump.seed_session_events(pending_session_events, clock.now_millis());
        pump.restore_decoder(idle_decoder);
        Ok(PreparedDriverTurn {
            driver: ProcessAdapterDriver::from_admission(
                pump,
                transport,
                control,
                lease,
                owner,
                clock,
                driver_admission,
            ),
            dispatch,
        })
    }
}

pub struct ActivationZeroProcessHandoff<H: HarnessProcess, J = CoordinatorActivationJournal> {
    pub parts: TeardownActivationParts<H::Adapter, J, H::Resources>,
    pub proof: ZeroProofOf<H>,
}

pub struct ActivationProjectionRecoveryHandoff<H: HarnessProcess, J = CoordinatorActivationJournal>
{
    pub parts: RecoveryActivationParts<H::Adapter, J, H::Resources>,
    pub proof: ZeroProofOf<H>,
}
