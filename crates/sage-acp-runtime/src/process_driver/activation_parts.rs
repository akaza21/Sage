use super::ZeroProofOf;
use crate::CoordinatorActivationJournal;
use std::sync::Arc;

use crate::{
    ActiveDispatch, AdapterPump, AdapterPumpError, CoordinatorActivationHandoff,
    IdleActivationParts, JournalHandle, PrepareDispatch, PrepareRecovery, ProjectIntentAuthority,
    ProjectionPublisher, RecoveryActivationParts, SendCoordinator, SessionPumpIntent,
    SessionTreeLease, SqliteAdapterBatchJournal, TeardownActivationParts,
};
use sage_acp_core::ActiveTurnIntent;
use sage_acp_core::IncrementalFrameDecoder;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_store::PrepareTurnCommand;

#[cfg(test)]
use super::FirstDeliveryUnknown;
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

mod harness_turn;
mod idle_diagnostic;
mod idle_stdout;
mod prepare;

#[derive(Debug, thiserror::Error)]
pub enum PrepareActivationTurnError {
    #[error("durable first-Turn preparation failed")]
    Prepare(crate::CoordinatorError),
    #[error("a duplicate first-Turn intent requires authoritative recovery")]
    Duplicate,
    #[error("the store-minted first-Turn identity is invalid")]
    Identity,
}

pub struct PrepareActivationTurnFailure<D> {
    pub parts: D,
    pub recovery: Option<PrepareRecovery>,
    pub error: PrepareActivationTurnError,
}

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
            retained: RetainedRecoveryGuard::from_prepared_turn(phase, prepared),
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "distinct required inputs; a parameter struct would only rename them"
    )]
    fn recovery(
        phase: &'static str,
        adapter: H::Adapter,
        resources: H::Resources,
        lease: SessionTreeLease,
        transport: H::Input,
        control: H::Tree,
        dispatch: ActiveDispatch,
        error: FirstTurnBindError,
    ) -> Box<Self> {
        Box::new(Self {
            error,
            retained: RetainedRecoveryGuard::from_bind_recovery(
                phase, adapter, resources, lease, transport, control, dispatch,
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
            || (self.parts.parts.config_pending()
                && !(started_by_harness
                    && self.parts.parts.harness_turn_authority()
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
            project_id: session.project_id.clone(),
            chat_id: session.chat_id.clone(),
            session_id: session.session_id.clone(),
            external_session_id: session.external_session_id.clone(),
            runtime_epoch: session.runtime_epoch,
        }
        .bind_turn(self.active_turn.clone());
        let pump_admission =
            match AdapterPump::<H::Adapter, SqliteAdapterBatchJournal, H::Resources>::admit(
                &pump_intent,
            ) {
                Ok(admission) => admission,
                Err(error) => {
                    return Err(FirstTurnBindFailure::retained(
                        "bind-pump-admit",
                        self,
                        FirstTurnBindError::Pump(error),
                    ));
                }
            };

        let PreparedActivationTurn {
            parts,
            dispatch,
            active_turn,
        } = self;
        let CompletedActivationDriverParts {
            parts,
            idle_decoder,
            transport,
            control,
            owner,
            clock,
        } = parts;
        let mut parts = parts;
        let pending_session_events = parts.take_pending_session_events();
        let (adapter, activation_journal, resources, session) = parts.into_parts();
        let (lease, handoff) = match activation_journal.into_handoff() {
            Ok(value) => value,
            Err(activation_journal) => {
                let prepared = PreparedActivationTurn {
                    parts: CompletedActivationDriverParts {
                        parts: IdleActivationParts::new(
                            adapter,
                            *activation_journal,
                            resources,
                            session,
                        )
                        .with_pending_session_events(pending_session_events),
                        idle_decoder,
                        transport,
                        control,
                        owner,
                        clock,
                    },
                    dispatch,
                    active_turn,
                };
                return Err(FirstTurnBindFailure::retained(
                    "bind-activation-journal",
                    prepared,
                    FirstTurnBindError::ActivationJournal,
                ));
            }
        };
        if handoff != CoordinatorActivationHandoff::Ready {
            return Err(FirstTurnBindFailure::recovery(
                "bind-activation-state",
                adapter,
                resources,
                lease,
                transport,
                control,
                dispatch,
                FirstTurnBindError::ActivationState(handoff),
            ));
        }
        let driver_admission = match ProcessAdapterDriver::<H>::admit(&lease, &owner) {
            Ok(admission) => admission,
            Err(error) => {
                return Err(FirstTurnBindFailure::recovery(
                    "bind-driver-admit",
                    adapter,
                    resources,
                    lease,
                    transport,
                    control,
                    dispatch,
                    FirstTurnBindError::Driver(error),
                ));
            }
        };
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
    #[cfg(test)]
    pub(crate) _first_delivery_unknown: Option<FirstDeliveryUnknown>,
}

pub struct ActivationProjectionRecoveryHandoff<H: HarnessProcess, J = CoordinatorActivationJournal>
{
    pub parts: RecoveryActivationParts<H::Adapter, J, H::Resources>,
    pub proof: ZeroProofOf<H>,
}
