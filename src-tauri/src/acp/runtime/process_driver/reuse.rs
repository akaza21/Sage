use std::sync::Arc;
#[cfg(all(test, windows, feature = "acp-fixture"))]
use std::time::Duration;

#[cfg(all(test, windows, feature = "acp-fixture"))]
use crate::acp::process::ZeroProcessToken;

use crate::acp::{
    bindings::adapter::{HarnessAdapter, ResourceMapper},
    process::TreeExit,
    runtime::{
        ActiveDispatch, ActiveTurnIntent, AdapterBatchJournal, CompletedPumpParts, PrepareDispatch,
        PrepareRecovery, ProjectIntentAuthority, SendCoordinator, SessionTreeLease,
    },
    store::PrepareTurnCommand,
};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_process::error::LaunchError;

mod harness_turn;

#[cfg(all(test, windows, feature = "acp-fixture"))]
use super::TeardownCause;
use super::{
    CoordinatorZeroToken, DriverClock, DriverError, DriverMailbox, ProcessAdapterDriver,
    ProcessTreeControl, StdinTransport, TreeLeaseOwner, driver::DriverState,
};

impl<A, J, R, T, C, L> ProcessAdapterDriver<A, J, R, T, C, L>
where
    A: HarnessAdapter,
    J: AdapterBatchJournal,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
    L: TreeLeaseOwner,
{
    pub(crate) fn try_complete_turn(
        self,
        mailbox: &DriverMailbox,
    ) -> CompleteTurnResult<A, J, R, T, C, L> {
        if !matches!(self.state, DriverState::Running)
            || self.first_delivery_unknown.is_some()
            || self.pending_exit.is_some()
            || !mailbox.queued_handoff_stdout().is_some_and(|stdout| {
                self.pump.next_turn_started() || self.pump.queued_stdout_repeats_terminal(&stdout)
            })
            || !self.pump.completed_turn_ready()
        {
            return Err(Box::new(RebindFailure {
                driver: self,
                error: DriverError::NotReusable,
            }));
        }
        let ProcessAdapterDriver {
            pump,
            transport,
            control,
            lease,
            owner,
            clock,
            state,
            first_delivery_unknown,
            durable_mutation_unknown,
            teardown_detail,
            harness_error,
            stderr_watermark,
            pending_exit,
        } = self;
        let completed = match pump.try_into_completed_parts() {
            Ok(value) => value,
            Err(error) => {
                let (pump, _) = *error;
                return Err(Box::new(RebindFailure {
                    driver: ProcessAdapterDriver {
                        pump,
                        transport,
                        control,
                        lease,
                        owner,
                        clock,
                        state,
                        first_delivery_unknown,
                        durable_mutation_unknown,
                        teardown_detail,
                        harness_error,
                        stderr_watermark,
                        pending_exit,
                    },
                    error: DriverError::NotReusable,
                }));
            }
        };
        Ok(CompletedDriverParts {
            completed,
            transport,
            control,
            lease,
            owner,
            clock,
        })
    }

    pub(crate) fn take_zero_process_handoff(
        &mut self,
    ) -> Result<ZeroProcessHandoff<L, C::ZeroProof>, DriverError> {
        self.take_zero_process_handoff_after(ProcessTreeControl::wait_zero)
    }

    fn take_zero_process_handoff_after(
        &mut self,
        wait_zero: impl FnOnce(&C) -> Result<(TreeExit, C::ZeroProof), LaunchError>,
    ) -> Result<ZeroProcessHandoff<L, C::ZeroProof>, DriverError> {
        let cause = self.teardown_cause().ok_or(DriverError::Tree)?;
        if self.lease.is_none() {
            return Err(DriverError::Tree);
        }
        let (exit, proof) = wait_zero(&self.control).map_err(|_| DriverError::Tree)?;
        let lease = self.lease.take().ok_or(DriverError::Tree)?;
        #[cfg(not(all(test, windows, feature = "acp-fixture")))]
        let _ = (exit, cause);
        Ok(ZeroProcessHandoff {
            lease,
            proof,
            #[cfg(all(test, windows, feature = "acp-fixture"))]
            exit,
            #[cfg(all(test, windows, feature = "acp-fixture"))]
            cause,
        })
    }
}

#[cfg(all(test, windows, feature = "acp-fixture"))]
impl<A, J, R, T, L> ProcessAdapterDriver<A, J, R, T, crate::acp::process::TreeControl, L>
where
    A: HarnessAdapter,
    J: AdapterBatchJournal,
    R: ResourceMapper,
    T: StdinTransport,
    L: TreeLeaseOwner,
{
    pub(crate) fn take_zero_process_handoff_within(
        &mut self,
        timeout: Duration,
    ) -> Result<ZeroProcessHandoff<L, ZeroProcessToken>, DriverError> {
        self.take_zero_process_handoff_after(|control| control.wait_zero_within(timeout))
    }
}

pub(crate) struct RebindFailure<D> {
    pub(crate) driver: D,
    pub(crate) error: DriverError,
}

pub(crate) type CompleteTurnResult<A, J, R, T, C, L> = Result<
    CompletedDriverParts<A, J, R, T, C, L>,
    Box<RebindFailure<ProcessAdapterDriver<A, J, R, T, C, L>>>,
>;

pub(crate) type BindTurnResult<A, J, R, T, C, L> = Result<
    ProcessAdapterDriver<A, J, R, T, C, L>,
    Box<RebindFailure<CompletedDriverParts<A, J, R, T, C, L>>>,
>;

pub(crate) struct CompletedDriverParts<A, J, R, T, C, L>
where
    A: HarnessAdapter,
    J: AdapterBatchJournal,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
    L: TreeLeaseOwner,
{
    pub(super) completed: CompletedPumpParts<A, J, R>,
    pub(super) transport: T,
    pub(super) control: C,
    pub(super) lease: Option<L>,
    pub(super) owner: RuntimeOwner,
    pub(super) clock: Arc<dyn DriverClock>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum PrepareDriverTurnError {
    #[error("the reusable driver no longer owns its live session tree")]
    MissingLease,
    #[error("durable next-Turn preparation failed")]
    Prepare(crate::acp::runtime::CoordinatorError),
    #[error("a duplicate next-Turn intent requires authoritative recovery")]
    Duplicate,
    #[error("the store-minted next-Turn identity is invalid")]
    Identity,
    #[error("the quiescent driver could not bind the prepared Turn")]
    Rebind(DriverError),
}

pub(crate) struct PrepareDriverTurnFailure<P> {
    pub(crate) parts: P,
    pub(crate) recovery: Option<PrepareRecovery>,
    pub(crate) error: PrepareDriverTurnError,
}

pub(crate) struct PreparedDriverTurn<A, J, R, T, C>
where
    A: HarnessAdapter,
    J: AdapterBatchJournal,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
{
    pub(crate) driver: ProcessAdapterDriver<A, J, R, T, C, SessionTreeLease>,
    pub(crate) dispatch: ActiveDispatch,
}

impl<A, J, R, T, C, L> CompletedDriverParts<A, J, R, T, C, L>
where
    A: HarnessAdapter,
    J: AdapterBatchJournal,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
    L: TreeLeaseOwner,
{
    pub(crate) fn terminal_cursor(&self) -> &crate::acp::store::AdapterTurnCursor {
        self.completed.terminal_cursor()
    }

    pub(crate) fn close_stdin(&mut self) {
        self.transport.close();
    }

    pub(crate) fn write_close_session(&mut self) {
        self.completed.write_close_session(&mut self.transport);
    }

    pub(crate) fn bind_turn(
        self,
        active_turn: ActiveTurnIntent,
    ) -> BindTurnResult<A, J, R, T, C, L> {
        self.rebind(|completed| completed.bind_turn(active_turn))
    }

    pub(crate) fn turn_started(&self) -> bool {
        self.completed.turn_started()
    }

    fn rebind(
        self,
        bind: impl FnOnce(
            CompletedPumpParts<A, J, R>,
        ) -> Result<
            crate::acp::runtime::AdapterPump<A, J, R>,
            Box<(
                CompletedPumpParts<A, J, R>,
                crate::acp::runtime::AdapterPumpError,
            )>,
        >,
    ) -> BindTurnResult<A, J, R, T, C, L> {
        let Self {
            completed,
            transport,
            control,
            lease,
            owner,
            clock,
        } = self;
        match bind(completed) {
            Ok(pump) => Ok(ProcessAdapterDriver {
                pump,
                transport,
                control,
                lease,
                owner,
                clock,
                state: DriverState::Running,
                first_delivery_unknown: None,
                durable_mutation_unknown: false,
                teardown_detail: None,
                harness_error: None,
                stderr_watermark: None,
                pending_exit: None,
            }),
            Err(error) => {
                let (completed, _) = *error;
                Err(Box::new(RebindFailure {
                    driver: Self {
                        completed,
                        transport,
                        control,
                        lease,
                        owner,
                        clock,
                    },
                    error: DriverError::NotReusable,
                }))
            }
        }
    }
}

impl<A, J, R, T, C> CompletedDriverParts<A, J, R, T, C, SessionTreeLease>
where
    A: HarnessAdapter,
    J: AdapterBatchJournal,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
{
    pub(crate) async fn park_after_zero(&mut self, token: crate::acp::process::ZeroProcessToken)
    where
        C::ZeroProof: CoordinatorZeroToken,
    {
        let Ok(proof) = token.try_into_coordinator_proof(self.owner.clone()) else {
            return;
        };
        let Some(lease) = self.lease.as_mut() else {
            return;
        };
        let Ok(exit_kind) =
            sage_acp_protocol::contract::RequiredText::new("exitKind", "hostShutdown")
        else {
            return;
        };
        let _ = lease
            .park_after_zero_process(
                crate::acp::store::ParkSessionCommand {
                    project_id: self.owner.project_id.clone(),
                    chat_id: self.owner.chat_id.clone(),
                    session_id: self.owner.session_id.clone(),
                    runtime_epoch: self.owner.runtime_epoch,
                    exit_kind,
                    now_millis: sage_core::time::now_millis(),
                },
                proof,
            )
            .await;
    }

    pub(crate) async fn prepare_and_bind<Auth: ProjectIntentAuthority>(
        self,
        coordinator: &SendCoordinator<Auth>,
        command: PrepareTurnCommand,
    ) -> Result<PreparedDriverTurn<A, J, R, T, C>, Box<PrepareDriverTurnFailure<Self>>> {
        let Some(lease) = self.lease.as_ref() else {
            return Err(Box::new(PrepareDriverTurnFailure {
                parts: self,
                recovery: None,
                error: PrepareDriverTurnError::MissingLease,
            }));
        };
        let prepared = match lease.prepare_turn(coordinator, command).await {
            Ok(prepared) => prepared,
            Err(failure) => {
                let crate::acp::runtime::PrepareFailure { error, recovery } = *failure;
                return Err(Box::new(PrepareDriverTurnFailure {
                    parts: self,
                    recovery,
                    error: PrepareDriverTurnError::Prepare(error),
                }));
            }
        };
        let dispatch = match prepared {
            PrepareDispatch::Applied(dispatch) => *dispatch,
            PrepareDispatch::Duplicate => {
                return Err(Box::new(PrepareDriverTurnFailure {
                    parts: self,
                    recovery: None,
                    error: PrepareDriverTurnError::Duplicate,
                }));
            }
        };
        let active_turn = match ActiveTurnIntent::store_minted(dispatch.turn_id().clone()) {
            Ok(active_turn) => active_turn,
            Err(_) => {
                return Err(Box::new(PrepareDriverTurnFailure {
                    parts: self,
                    recovery: Some(PrepareRecovery::Committed(Box::new(dispatch))),
                    error: PrepareDriverTurnError::Identity,
                }));
            }
        };
        match self.bind_turn(active_turn) {
            Ok(driver) => Ok(PreparedDriverTurn { driver, dispatch }),
            Err(failure) => Err(Box::new(PrepareDriverTurnFailure {
                parts: failure.driver,
                recovery: Some(PrepareRecovery::Committed(Box::new(dispatch))),
                error: PrepareDriverTurnError::Rebind(failure.error),
            })),
        }
    }
}

/// Fail-closed ownership handoff after zero-process convergence for a
/// post-activation process driver.
pub(crate) struct ZeroProcessHandoff<L, P> {
    pub(crate) lease: L,
    pub(crate) proof: P,
    #[cfg(all(test, windows, feature = "acp-fixture"))]
    pub(crate) exit: TreeExit,
    #[cfg(all(test, windows, feature = "acp-fixture"))]
    pub(crate) cause: TeardownCause,
}
