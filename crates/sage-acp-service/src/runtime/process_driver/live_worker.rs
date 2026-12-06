use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use crate::runtime::{
    CoordinatorActivationJournal, HostCancelIntent, HostError, JournalHandle,
    ProjectIntentAuthority, ProjectionPublisher, SendCoordinator, SessionCoordinator,
    SqliteAdapterBatchJournal,
};
use sage_acp_core::adapter::{HarnessAdapter, ResourceMapper};
use sage_acp_protocol::{lifecycle::TurnState, scheduler::RuntimeOwner};

use super::{
    ActiveCloseBeginState, CloseError, CloseFailure, ClosingProcessWrite,
    CompletedActivationDriverParts, CompletedDriverParts, CoordinatorZeroToken, DriverClock,
    DriverMailbox, IdleCloseBeginState, IdleCloseFailure, IdleClosingState, IdleZeroState,
    PreparedActivationTurn, PreparedProcessWrite, PreparedWriteFailure, ProcessTreeControl,
    ReusableCloseBeginState, ReusableClosingState, ReusableZeroState, StdinTransport,
    WorkerCommand, WorkerEnvelope, WorkerReply, ZeroCloseState,
};

mod active_close;
mod idle;
mod recovery;
mod retained;
mod reusable;
pub(super) use retained::RetainedRecoveryGuard;
mod session_config;
mod terminal_state;
mod turn;
mod turn_handoff;
mod turn_park;
mod turn_steer;
mod write_recovery;

pub(crate) struct FirstTurnWorkerContext<Auth> {
    pub owner: RuntimeOwner,
    pub coordinator: SendCoordinator<Auth>,
    pub journal: JournalHandle,
    pub publisher: Arc<dyn ProjectionPublisher>,
    pub clock: Arc<dyn DriverClock>,
    pub mailbox: Arc<DriverMailbox>,
    pub session_recovery: Option<SessionCoordinator>,
    pub zero_sequence: AtomicU64,
}

impl<Auth> FirstTurnWorkerContext<Auth> {
    fn next_zero_token(&self) -> Option<u64> {
        self.zero_sequence
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |value| {
                value.checked_add(1)
            })
            .ok()
            .and_then(|previous| previous.checked_add(1))
    }
}

pub(crate) enum FirstTurnWorkerState<A, R, T, C>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
    C::ZeroProof: CoordinatorZeroToken,
{
    Idle(Box<CompletedActivationDriverParts<A, CoordinatorActivationJournal, R, T, C>>),
    Prepared {
        turn: Box<PreparedActivationTurn<A, R, T, C>>,
        prompt: crate::transcript_quote::Prompt,
        access_mode: sage_acp_protocol::access_mode::SessionAccessMode,
    },
    Active(Box<PreparedProcessWrite<A, SqliteAdapterBatchJournal, R, T, C>>),
    Reusable(
        Box<
            CompletedDriverParts<
                A,
                SqliteAdapterBatchJournal,
                R,
                T,
                C,
                crate::runtime::SessionTreeLease,
            >,
        >,
    ),
    ReusableDraining(Box<ReusableClosingState<A, SqliteAdapterBatchJournal, R, T, C>>),
    ReusableZero(Box<ReusableZeroState<A, SqliteAdapterBatchJournal, R, T, C>>),
    Draining(Box<ClosingProcessWrite<A, SqliteAdapterBatchJournal, R, T, C>>),
    Zero(Box<ZeroCloseState<A, SqliteAdapterBatchJournal, R, T, C>>),
    IdleDraining(Box<IdleClosingState<A, R, T, C>>),
    IdleZero(Box<IdleZeroState<A, R, T, C>>),
    Closed,
    Recovery(Box<FirstTurnWorkerRecovery<A, R, T, C>>),
}

#[allow(
    clippy::type_complexity,
    reason = "spells out the generic driver types used only at this site"
)]
pub(crate) enum FirstTurnWorkerRecovery<A, R, T, C>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
    C::ZeroProof: CoordinatorZeroToken,
{
    Halted(Box<RetainedRecoveryGuard<A, R, T, C>>),
    BeginSend {
        failure:
            Box<PreparedWriteFailure<PreparedProcessWrite<A, SqliteAdapterBatchJournal, R, T, C>>>,
        owner: RuntimeOwner,
        turn_id: sage_acp_protocol::contract::SageTurnId,
    },
    BeginSendRetry {
        failure:
            Box<PreparedWriteFailure<PreparedProcessWrite<A, SqliteAdapterBatchJournal, R, T, C>>>,
        owner: RuntimeOwner,
        turn_id: sage_acp_protocol::contract::SageTurnId,
    },
    BeginCancel {
        failure:
            Box<PreparedWriteFailure<PreparedProcessWrite<A, SqliteAdapterBatchJournal, R, T, C>>>,
        intent: HostCancelIntent,
    },
    Observe {
        failure:
            Box<PreparedWriteFailure<PreparedProcessWrite<A, SqliteAdapterBatchJournal, R, T, C>>>,
        owner: RuntimeOwner,
        turn_id: sage_acp_protocol::contract::SageTurnId,
        observation: sage_acp_store::store::SendObservation,
    },
    ObserveRetry {
        failure:
            Box<PreparedWriteFailure<PreparedProcessWrite<A, SqliteAdapterBatchJournal, R, T, C>>>,
        owner: RuntimeOwner,
        turn_id: sage_acp_protocol::contract::SageTurnId,
        observation: sage_acp_store::store::SendObservation,
    },
    Terminal {
        failure:
            Box<PreparedWriteFailure<PreparedProcessWrite<A, SqliteAdapterBatchJournal, R, T, C>>>,
        owner: RuntimeOwner,
        cursor: sage_acp_store::store::AdapterTurnCursor,
    },
    BeginClose(Box<CloseFailure<ActiveCloseBeginState<A, SqliteAdapterBatchJournal, R, T, C>>>),
    Converge(Box<CloseFailure<ClosingProcessWrite<A, SqliteAdapterBatchJournal, R, T, C>>>),
    Finalize(Box<CloseFailure<ZeroCloseState<A, SqliteAdapterBatchJournal, R, T, C>>>),
    IdleBegin(Box<IdleCloseFailure<IdleCloseBeginState<A, R, T, C>>>),
    IdleConverge(Box<IdleCloseFailure<IdleClosingState<A, R, T, C>>>),
    IdleFinalize(Box<IdleCloseFailure<IdleZeroState<A, R, T, C>>>),
    ReusableBegin(
        Box<CloseFailure<ReusableCloseBeginState<A, SqliteAdapterBatchJournal, R, T, C>>>,
    ),
    ReusableConverge(
        Box<CloseFailure<ReusableClosingState<A, SqliteAdapterBatchJournal, R, T, C>>>,
    ),
    ReusableFinalize(Box<CloseFailure<ReusableZeroState<A, SqliteAdapterBatchJournal, R, T, C>>>),
}

impl<A, R, T, C> FirstTurnWorkerState<A, R, T, C>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
    C::ZeroProof: CoordinatorZeroToken,
{
    pub(crate) async fn handle<Auth: ProjectIntentAuthority>(
        self,
        context: &FirstTurnWorkerContext<Auth>,
        envelope: WorkerEnvelope,
    ) -> Self {
        if context.mailbox.reader_terminal_queued()
            && matches!(
                &envelope.command,
                WorkerCommand::PreparePrompt(_) | WorkerCommand::DispatchPrompt { .. }
            )
        {
            envelope.reject(HostError::RecoveryRequired);
            return self;
        }
        match self {
            Self::Idle(parts) => boxed(|| turn::handle_idle(parts, context, envelope)).await,
            Self::Prepared {
                turn,
                prompt,
                access_mode,
            } => {
                boxed(|| turn::handle_prepared(turn, prompt, access_mode, context, envelope)).await
            }
            Self::Active(active) => boxed(|| turn::handle_active(active, context, envelope)).await,
            Self::Reusable(parts) => {
                boxed(|| turn::handle_reusable(parts, context, envelope)).await
            }
            Self::ReusableDraining(closing) => {
                boxed(|| reusable::handle_draining(closing, context, envelope)).await
            }
            Self::ReusableZero(zero) => {
                boxed(|| reusable::handle_zero(zero, context, envelope)).await
            }
            Self::Draining(closing) => {
                boxed(|| active_close::handle_draining(closing, context, envelope)).await
            }
            Self::Zero(zero) => boxed(|| active_close::handle_zero(zero, context, envelope)).await,
            Self::IdleDraining(closing) => {
                boxed(|| idle::handle_draining(closing, context, envelope)).await
            }
            Self::IdleZero(zero) => boxed(|| idle::handle_zero(zero, context, envelope)).await,
            Self::Closed => {
                if matches!(envelope.command, WorkerCommand::Shutdown) {
                    envelope.respond(Ok(WorkerReply::Unit));
                } else {
                    envelope.reject(HostError::Closed);
                }
                Self::Closed
            }
            Self::Recovery(recovery) => match *recovery {
                FirstTurnWorkerRecovery::Finalize(failure) => {
                    boxed(|| active_close::handle_zero(Box::new(failure.state), context, envelope))
                        .await
                }
                FirstTurnWorkerRecovery::BeginClose(failure) => {
                    boxed(|| active_close::handle_begin(failure.state, context, envelope)).await
                }
                FirstTurnWorkerRecovery::Converge(failure) => {
                    boxed(|| {
                        active_close::handle_draining(Box::new(failure.state), context, envelope)
                    })
                    .await
                }
                FirstTurnWorkerRecovery::IdleBegin(failure) => {
                    boxed(|| idle::handle_begin(failure.state, context, envelope)).await
                }
                FirstTurnWorkerRecovery::IdleConverge(failure) => {
                    boxed(|| idle::handle_draining(Box::new(failure.state), context, envelope))
                        .await
                }
                FirstTurnWorkerRecovery::IdleFinalize(failure) => {
                    boxed(|| idle::handle_zero(Box::new(failure.state), context, envelope)).await
                }
                FirstTurnWorkerRecovery::ReusableBegin(failure) => {
                    boxed(|| reusable::handle_begin(failure.state, context, envelope)).await
                }
                FirstTurnWorkerRecovery::ReusableConverge(failure) => {
                    boxed(|| reusable::handle_draining(Box::new(failure.state), context, envelope))
                        .await
                }
                FirstTurnWorkerRecovery::ReusableFinalize(failure) => {
                    boxed(|| reusable::handle_zero(Box::new(failure.state), context, envelope))
                        .await
                }
                send => boxed(|| recovery::handle_send(send, context, envelope)).await,
            },
        }
    }
}

impl<A, R, T, C> FirstTurnWorkerState<A, R, T, C>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
    C::ZeroProof: CoordinatorZeroToken,
{
    pub(crate) async fn commit_unfinished_replies(&mut self) {
        if let Self::Active(active) = self
            && !active.has_durable_terminal()
        {
            let _ = active.turn.driver.commit_unfinished_replies().await;
        }
    }

    pub(crate) fn close_stdin_after_durable_completed(&mut self) {
        match self {
            Self::Reusable(parts) => {
                parts.write_close_session();
                parts.close_stdin();
            }
            Self::Active(active) => {
                if active.has_durable_terminal() {
                    active.write_close_session();
                }
                active.close_stdin();
            }
            _ => {}
        }
    }

    pub(crate) fn close_stdin_for_shutdown(&mut self) -> bool {
        match self {
            Self::Reusable(_) | Self::Active(_) => {
                self.close_stdin_after_durable_completed();
                true
            }
            Self::Idle(parts) => {
                parts.transport.close();
                true
            }
            Self::Prepared { turn, .. } => {
                turn.parts.transport.close();
                true
            }
            Self::ReusableDraining(_)
            | Self::ReusableZero(_)
            | Self::Draining(_)
            | Self::Zero(_)
            | Self::IdleDraining(_)
            | Self::IdleZero(_)
            | Self::Closed => true,
            Self::Recovery(_) => false,
        }
    }

    pub(crate) async fn park_after_zero(
        &mut self,
        token: sage_acp_core::process::ZeroProcessToken,
    ) {
        match self {
            Self::Reusable(parts) => parts.park_after_zero(token).await,
            Self::ReusableDraining(closing) => closing.park_after_zero(token).await,
            Self::ReusableZero(zero) => zero.park_after_zero(token).await,
            Self::Active(active) if active.has_durable_terminal() => {
                active.park_after_zero(token).await;
            }
            Self::Recovery(recovery) => match recovery.as_mut() {
                FirstTurnWorkerRecovery::ReusableBegin(failure) => {
                    failure.state.park_after_zero(token).await;
                }
                FirstTurnWorkerRecovery::ReusableConverge(failure) => {
                    failure.state.park_after_zero(token).await;
                }
                FirstTurnWorkerRecovery::ReusableFinalize(failure) => {
                    failure.state.park_after_zero(token).await;
                }
                _ => {}
            },
            _ => {}
        }
    }
}

fn map_close(error: &CloseError) -> HostError {
    match error {
        CloseError::Intent => HostError::Intent,
        CloseError::Session(_)
        | CloseError::Write(_)
        | CloseError::Driver(_)
        | CloseError::Proof => HostError::RecoveryRequired,
    }
}

#[inline(never)]
pub(in crate::runtime::process_driver) fn boxed<F: std::future::Future>(
    make: impl FnOnce() -> F,
) -> std::pin::Pin<Box<F>> {
    Box::pin(make())
}
