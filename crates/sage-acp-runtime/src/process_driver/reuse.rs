use crate::SqliteAdapterBatchJournal;
use std::sync::Arc;

use crate::{
    ActiveDispatch, AdapterBatchJournal, CompletedPumpParts, CoordinatorZeroToken, PrepareDispatch,
    PrepareRecovery, ProjectIntentAuthority, SendCoordinator, SessionTreeLease, StdinTransport,
};
use sage_acp_core::ActiveTurnIntent;
use sage_acp_core::TreeExit;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_store::PrepareTurnCommand;
use sage_process::error::LaunchError;

mod harness_turn;

use super::{
    DriverClock, DriverError, DriverMailbox, HarnessProcess, ProcessAdapterDriver,
    ProcessTreeControl, TreeLeaseOwner, ZeroProofOf, driver::DriverState,
};

impl<H: HarnessProcess, J: AdapterBatchJournal, L: TreeLeaseOwner> ProcessAdapterDriver<H, J, L> {
    pub(crate) fn try_complete_turn(self, mailbox: &DriverMailbox) -> CompleteTurnResult<H, J, L> {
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

    pub fn take_zero_process_handoff(
        &mut self,
    ) -> Result<ZeroProcessHandoff<L, ZeroProofOf<H>>, DriverError> {
        self.take_zero_process_handoff_after(ProcessTreeControl::wait_zero)
    }

    fn take_zero_process_handoff_after(
        &mut self,
        wait_zero: impl FnOnce(&H::Tree) -> Result<(TreeExit, ZeroProofOf<H>), LaunchError>,
    ) -> Result<ZeroProcessHandoff<L, ZeroProofOf<H>>, DriverError> {
        let cause = self.teardown_cause().ok_or(DriverError::Tree)?;
        if self.lease.is_none() {
            return Err(DriverError::Tree);
        }
        let (exit, proof) = wait_zero(&self.control).map_err(|_| DriverError::Tree)?;
        let lease = self.lease.take().ok_or(DriverError::Tree)?;
        let _ = (exit, cause);
        Ok(ZeroProcessHandoff { lease, proof })
    }
}

pub(crate) struct RebindFailure<D> {
    pub driver: D,
    pub error: DriverError,
}

pub(super) type CompleteTurnResult<H, J, L> =
    Result<CompletedDriverParts<H, J, L>, Box<RebindFailure<ProcessAdapterDriver<H, J, L>>>>;

pub(super) type BindTurnResult<H, J, L> =
    Result<ProcessAdapterDriver<H, J, L>, Box<RebindFailure<CompletedDriverParts<H, J, L>>>>;

pub(super) type CompletedPump<H, J = SqliteAdapterBatchJournal> =
    CompletedPumpParts<<H as HarnessProcess>::Adapter, J, <H as HarnessProcess>::Resources>;

pub(crate) struct CompletedDriverParts<
    H: HarnessProcess,
    J: AdapterBatchJournal = SqliteAdapterBatchJournal,
    L: TreeLeaseOwner = SessionTreeLease,
> {
    pub(super) completed: CompletedPump<H, J>,
    pub(super) transport: H::Input,
    pub(super) control: H::Tree,
    pub(super) lease: Option<L>,
    pub(super) owner: RuntimeOwner,
    pub(super) clock: Arc<dyn DriverClock>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum PrepareDriverTurnError {
    #[error("the reusable driver no longer owns its live session tree")]
    MissingLease,
    #[error("durable next-Turn preparation failed")]
    Prepare(crate::CoordinatorError),
    #[error("a duplicate next-Turn intent requires authoritative recovery")]
    Duplicate,
    #[error("the store-minted next-Turn identity is invalid")]
    Identity,
    #[error("the quiescent driver could not bind the prepared Turn")]
    Rebind(DriverError),
}

pub(crate) struct PrepareDriverTurnFailure<P> {
    pub parts: P,
    pub recovery: Option<PrepareRecovery>,
    pub error: PrepareDriverTurnError,
}

pub struct PreparedDriverTurn<H: HarnessProcess, J: AdapterBatchJournal = SqliteAdapterBatchJournal>
{
    pub driver: ProcessAdapterDriver<H, J>,
    pub dispatch: ActiveDispatch,
}

impl<H: HarnessProcess, J: AdapterBatchJournal, L: TreeLeaseOwner> CompletedDriverParts<H, J, L> {
    pub(crate) fn terminal_cursor(&self) -> &sage_acp_store::AdapterTurnCursor {
        self.completed.terminal_cursor()
    }

    pub(crate) fn close_stdin(&mut self) {
        self.transport.close();
    }

    pub(crate) fn write_close_session(&mut self) {
        self.completed.write_close_session(&mut self.transport);
    }

    pub(crate) fn bind_turn(self, active_turn: ActiveTurnIntent) -> BindTurnResult<H, J, L> {
        self.rebind(|completed| completed.bind_turn(active_turn))
    }

    pub(crate) fn turn_started(&self) -> bool {
        self.completed.turn_started()
    }

    fn rebind(
        self,
        bind: impl FnOnce(
            CompletedPump<H, J>,
        ) -> Result<
            crate::AdapterPump<H::Adapter, J, H::Resources>,
            Box<(CompletedPump<H, J>, crate::AdapterPumpError)>,
        >,
    ) -> BindTurnResult<H, J, L> {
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

impl<H: HarnessProcess, J: AdapterBatchJournal> CompletedDriverParts<H, J> {
    pub(crate) async fn park_after_zero(&mut self, token: sage_acp_core::ZeroProcessToken) {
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
                sage_acp_store::ParkSessionCommand {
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
    ) -> Result<PreparedDriverTurn<H, J>, Box<PrepareDriverTurnFailure<Self>>> {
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
                let crate::PrepareFailure { error, recovery } = *failure;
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

pub struct ZeroProcessHandoff<L, P> {
    pub lease: L,
    pub proof: P,
}
