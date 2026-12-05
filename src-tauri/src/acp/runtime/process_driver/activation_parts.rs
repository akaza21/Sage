use std::sync::Arc;

use crate::acp::{
    bindings::adapter::{HarnessAdapter, ResourceMapper},
    runtime::{
        ActiveDispatch, ActiveTurnIntent, AdapterPump, AdapterPumpError,
        CoordinatorActivationHandoff, CoordinatorActivationJournal, IdleActivationParts,
        JournalHandle, PrepareDispatch, PrepareRecovery, ProjectIntentAuthority,
        ProjectionPublisher, RecoveryActivationParts, SendCoordinator, SessionPumpIntent,
        SessionTreeLease, SqliteAdapterBatchJournal, TeardownActivationParts,
    },
    store::PrepareTurnCommand,
    transport::IncrementalFrameDecoder,
};
use sage_acp_protocol::scheduler::RuntimeOwner;

#[cfg(test)]
use super::FirstDeliveryUnknown;
use super::{
    ActivationDriverError, DriverClock, DriverError, PreparedDriverTurn, ProcessAdapterDriver,
    ProcessTreeControl, StdinTransport, live_worker::RetainedRecoveryGuard,
};

pub(crate) struct ActivationRebindFailure<D> {
    pub(crate) driver: D,
    pub(crate) error: ActivationDriverError,
}

pub(crate) type ActivationDriverHandoff<T, D> = Result<T, Box<ActivationRebindFailure<D>>>;

pub(crate) struct CompletedActivationDriverParts<A, J, R, T, C> {
    pub(crate) parts: IdleActivationParts<A, J, R>,
    pub(crate) idle_decoder: IncrementalFrameDecoder,
    pub(crate) transport: T,
    pub(crate) control: C,
    pub(crate) owner: RuntimeOwner,
    pub(crate) clock: Arc<dyn DriverClock>,
}

mod harness_turn;
mod idle_diagnostic;
mod idle_stdout;
mod prepare;

#[derive(Debug, thiserror::Error)]
pub(crate) enum PrepareActivationTurnError {
    #[error("durable first-Turn preparation failed")]
    Prepare(crate::acp::runtime::CoordinatorError),
    #[error("a duplicate first-Turn intent requires authoritative recovery")]
    Duplicate,
    #[error("the store-minted first-Turn identity is invalid")]
    Identity,
}

pub(crate) struct PrepareActivationTurnFailure<D> {
    pub(crate) parts: D,
    pub(crate) recovery: Option<PrepareRecovery>,
    pub(crate) error: PrepareActivationTurnError,
}

pub(crate) struct PreparedActivationTurn<A, R, T, C> {
    pub(crate) parts: CompletedActivationDriverParts<A, CoordinatorActivationJournal, R, T, C>,
    pub(crate) dispatch: ActiveDispatch,
    pub(crate) active_turn: ActiveTurnIntent,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum FirstTurnBindError {
    #[error("adapter pump could not bind first Turn: {0}")]
    Pump(AdapterPumpError),
    #[error("activation journal handoff is incomplete")]
    ActivationJournal,
    #[error("activation coordinator handoff is not ready: {0:?}")]
    ActivationState(CoordinatorActivationHandoff),
    #[error("process adapter driver could not admit first Turn: {0:?}")]
    Driver(DriverError),
}

pub(crate) struct FirstTurnBindFailure<A, R, T, C>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
{
    pub(crate) error: FirstTurnBindError,
    pub(crate) retained: RetainedRecoveryGuard<A, R, T, C>,
}

impl<A, R, T, C> FirstTurnBindFailure<A, R, T, C>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
{
    pub(crate) fn retained(
        phase: &'static str,
        prepared: PreparedActivationTurn<A, R, T, C>,
        error: FirstTurnBindError,
    ) -> Box<Self> {
        Box::new(Self {
            error,
            retained: RetainedRecoveryGuard::from_prepared_turn(phase, prepared),
        })
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "distinct required inputs; a parameter struct would only rename them"
    )]
    fn recovery(
        phase: &'static str,
        adapter: A,
        resources: R,
        lease: SessionTreeLease,
        transport: T,
        control: C,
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

pub(crate) type FirstTurnDriverResult<A, R, T, C> = Result<
    PreparedDriverTurn<A, SqliteAdapterBatchJournal, R, T, C>,
    Box<FirstTurnBindFailure<A, R, T, C>>,
>;

impl<A, R, T, C> PreparedActivationTurn<A, R, T, C>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
{
    fn bind_driver_for(
        self,
        journal: JournalHandle,
        publisher: Arc<dyn ProjectionPublisher>,
        started_by_harness: bool,
    ) -> FirstTurnDriverResult<A, R, T, C> {
        if started_by_harness != self.parts.parts.turn_started()
            || (!self.parts.idle_decoder.is_frame_aligned() && !started_by_harness)
            || (self.parts.parts.config_pending()
                && !(started_by_harness
                    && self.parts.parts.harness_turn_authority()
                        == Some(crate::acp::bindings::adapter::HarnessTurnAuthority::Questions)))
        {
            return Err(FirstTurnBindFailure::retained(
                "bind-precondition",
                self,
                FirstTurnBindError::Pump(AdapterPumpError::Intent),
            ));
        }
        #[cfg(feature = "acp-fixture")]
        let characterization_observation = self
            .parts
            .parts
            .journal()
            .lease()
            .characterization_observation();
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
            match AdapterPump::<A, SqliteAdapterBatchJournal, R>::admit(&pump_intent) {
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
        let driver_admission = match ProcessAdapterDriver::<
            A,
            SqliteAdapterBatchJournal,
            R,
            T,
            C,
            SessionTreeLease,
        >::admit(&lease, &owner)
        {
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
        #[cfg(feature = "acp-fixture")]
        let adapter_journal = match characterization_observation {
            Some(observation) => adapter_journal.with_characterization_observation(observation),
            None => adapter_journal,
        };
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

pub(crate) struct ActivationZeroProcessHandoff<A, J, R, P> {
    pub(crate) parts: TeardownActivationParts<A, J, R>,
    pub(crate) proof: P,
    #[cfg(all(test, windows, feature = "acp-fixture"))]
    pub(crate) owner: RuntimeOwner,
    #[cfg(test)]
    pub(crate) first_delivery_unknown: Option<FirstDeliveryUnknown>,
}

pub(crate) struct ActivationProjectionRecoveryHandoff<A, J, R, P> {
    pub(crate) parts: RecoveryActivationParts<A, J, R>,
    pub(crate) proof: P,
}
