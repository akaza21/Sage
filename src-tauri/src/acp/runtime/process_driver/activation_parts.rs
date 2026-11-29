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

use super::{
    ActivationDriverError, DriverClock, DriverError, FirstDeliveryUnknown, PreparedDriverTurn,
    ProcessAdapterDriver, ProcessTreeControl, StdinTransport, TeardownCause,
};

#[expect(
    dead_code,
    reason = "the failure hands the driver back; nothing reads its cause yet"
)]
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

impl<A, J, R, T, C> CompletedActivationDriverParts<A, J, R, T, C>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport,
{
    pub(crate) fn accept_idle_stdout_chunk(
        &mut self,
        chunk: &[u8],
    ) -> Result<(), AdapterPumpError> {
        if self.parts.child_read_pending() {
            self.idle_decoder.enable_recoverable_oversize();
        } else {
            self.idle_decoder.disable_recoverable_oversize();
        }
        self.idle_decoder
            .set_oversize_skip(self.parts.skips_oversize_frames());
        let mut frame = if chunk.is_empty() {
            self.idle_decoder.drain_pending()
        } else {
            self.idle_decoder.push_chunk(chunk)
        }
        .map_err(|error| {
            let method = self
                .idle_decoder
                .take_rejected_method()
                .or_else(|| crate::acp::transport::extract_wire_tag(chunk));
            AdapterPumpError::Frame(crate::acp::transport::FrameFailure::from_transport(
                error, method,
            ))
        })?;
        let mut nonfatal_refusal = None;
        loop {
            if let Some(id) = self.idle_decoder.take_oversize_id() {
                self.parts.accept_oversized_response(id).map_err(|_| {
                    AdapterPumpError::Frame(crate::acp::transport::FrameFailure::kind_only(
                        crate::acp::transport::FrameFailureKind::OversizedAnswer,
                    ))
                })?;
                if !self.parts.child_read_pending() {
                    self.idle_decoder.disable_recoverable_oversize();
                }
            }
            if let Some(frame) = frame {
                if let Err(structural_error) = self.parts.validate_ingress(&frame) {
                    let batch = self
                        .parts
                        .recover_structural_frame(&frame, structural_error)
                        .map_err(|_| {
                            log_idle_frame_rejection(&frame, "invalid-structure");
                            AdapterPumpError::Frame(
                                crate::acp::transport::FrameFailure::from_structure(
                                    structural_error,
                                    &frame,
                                    self.parts.frame_rejection_note(),
                                ),
                            )
                        })?;
                    self.parts.accept_idle_batch(batch, &mut self.transport)?;
                } else if crate::acp::runtime::activation_pump::is_available_commands_update(
                    &frame,
                    self.parts.session().external_session_id.as_str(),
                ) {
                    self.parts.receive_command_update(&frame).map_err(|_| {
                        AdapterPumpError::Frame(
                            crate::acp::transport::FrameFailure::from_command_update(
                                &frame,
                                self.parts.frame_rejection_note(),
                            ),
                        )
                    })?;
                } else {
                    match self.parts.ingest_idle_frame(&frame) {
                        Ok(batch) => {
                            if let Err(error) =
                                self.parts.accept_idle_batch(batch, &mut self.transport)
                            {
                                log_idle_frame_rejection(&frame, "non-ignorable-event");
                                return Err(error);
                            }
                        }
                        Err(
                            crate::acp::bindings::adapter::AdapterRuntimeError::ConfigMutationRejected,
                        ) => {
                            nonfatal_refusal =
                                Some(crate::acp::runtime::NonfatalRefusal::ConfigMutation);
                        }
                        Err(crate::acp::bindings::adapter::AdapterRuntimeError::BatchBytes
                            | crate::acp::bindings::adapter::AdapterRuntimeError::BatchCount) => {
                            return Err(AdapterPumpError::BatchCapacity);
                        }
                        Err(_) => {
                            log_idle_frame_rejection(&frame, "adapter-rejected");
                            return Err(AdapterPumpError::Frame(
                                crate::acp::transport::FrameFailure::from_adapter(
                                    &frame,
                                    self.parts.frame_rejection_note(),
                                ),
                            ));
                        }
                    }
                }
            }
            if self.parts.turn_started() || !self.idle_decoder.has_pending_input() {
                return nonfatal_refusal.map_or(Ok(()), |nonfatal_refusal| {
                    Err(AdapterPumpError::Refused(nonfatal_refusal))
                });
            }
            frame = self.idle_decoder.drain_pending().map_err(|error| {
                let method = self.idle_decoder.take_rejected_method();
                AdapterPumpError::Frame(crate::acp::transport::FrameFailure::from_transport(
                    error, method,
                ))
            })?;
        }
    }
}

mod harness_turn;
mod idle_diagnostic;
mod prepare;
use idle_diagnostic::log_idle_frame_rejection;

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

#[expect(
    dead_code,
    reason = "the cause travels with the recovery parts; nothing reads it yet"
)]
pub(crate) enum FirstTurnBindError {
    Pump(AdapterPumpError),
    ActivationJournal,
    ActivationState(CoordinatorActivationHandoff),
    Driver(DriverError),
}

#[expect(dead_code, reason = "held so recovery owns these parts until teardown")]
pub(crate) struct FirstTurnRecoveryParts<A, R, T, C> {
    pub(crate) adapter: A,
    pub(crate) resources: R,
    pub(crate) session: crate::acp::runtime::ActivatedSession,
    pub(crate) lease: SessionTreeLease,
    pub(crate) transport: T,
    pub(crate) control: C,
    pub(crate) owner: RuntimeOwner,
    pub(crate) clock: Arc<dyn DriverClock>,
    pub(crate) dispatch: ActiveDispatch,
    pub(crate) active_turn: ActiveTurnIntent,
    pub(crate) error: FirstTurnBindError,
}

#[expect(
    dead_code,
    reason = "held so the failure owns the prepared turn until teardown"
)]
pub(crate) enum FirstTurnBindFailure<A, R, T, C> {
    Retained {
        prepared: PreparedActivationTurn<A, R, T, C>,
        error: FirstTurnBindError,
    },
    Recovery(FirstTurnRecoveryParts<A, R, T, C>),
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
            return Err(Box::new(FirstTurnBindFailure::Retained {
                prepared: self,
                error: FirstTurnBindError::Pump(AdapterPumpError::Intent),
            }));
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
                    return Err(Box::new(FirstTurnBindFailure::Retained {
                        prepared: self,
                        error: FirstTurnBindError::Pump(error),
                    }));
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
                return Err(Box::new(FirstTurnBindFailure::Retained {
                    prepared,
                    error: FirstTurnBindError::ActivationJournal,
                }));
            }
        };
        if handoff != CoordinatorActivationHandoff::Ready {
            return Err(Box::new(FirstTurnBindFailure::Recovery(
                FirstTurnRecoveryParts {
                    adapter,
                    resources,
                    session,
                    lease,
                    transport,
                    control,
                    owner,
                    clock,
                    dispatch,
                    active_turn,
                    error: FirstTurnBindError::ActivationState(handoff),
                },
            )));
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
                return Err(Box::new(FirstTurnBindFailure::Recovery(
                    FirstTurnRecoveryParts {
                        adapter,
                        resources,
                        session,
                        lease,
                        transport,
                        control,
                        owner,
                        clock,
                        dispatch,
                        active_turn,
                        error: FirstTurnBindError::Driver(error),
                    },
                )));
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

#[expect(
    dead_code,
    reason = "held so the handoff owns the zero-process proof; nothing reads its cause yet"
)]
pub(crate) struct ActivationZeroProcessHandoff<A, J, R, P> {
    pub(crate) parts: TeardownActivationParts<A, J, R>,
    pub(crate) proof: P,
    pub(crate) exit: crate::acp::process::TreeExit,
    pub(crate) cause: TeardownCause,
    pub(crate) owner: RuntimeOwner,
    pub(crate) first_delivery_unknown: Option<FirstDeliveryUnknown>,
}

#[expect(
    dead_code,
    reason = "held so the handoff owns the recovery state; nothing reads its owner yet"
)]
pub(crate) struct ActivationProjectionRecoveryHandoff<A, J, R, P> {
    pub(crate) parts: RecoveryActivationParts<A, J, R>,
    pub(crate) proof: P,
    pub(crate) owner: RuntimeOwner,
    pub(crate) first_delivery_unknown: Option<FirstDeliveryUnknown>,
}
