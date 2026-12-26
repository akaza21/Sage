use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use crate::{
    HostError, JournalHandle, ProjectIntentAuthority, ProjectionPublisher, SendCoordinator,
    SessionCoordinator, StdinTransport,
};
use sage_acp_protocol::{lifecycle::TurnState, scheduler::RuntimeOwner};

use super::{
    CompletedActivationDriverParts, CompletedDriverParts, DriverClock, DriverMailbox,
    HarnessProcess, PreparedActivationTurn, PreparedProcessWrite, WorkerCommand, WorkerEnvelope,
    WorkerReply, WorkerZeroProof,
};

mod closing;
mod retained;
mod session_config;
mod terminal_state;
mod turn;
mod turn_park;
mod turn_steer;
mod turn_write;

use closing::ClosingSession;
pub(super) use retained::{RetainParts, RetainedRecoveryGuard, halted};
use turn_write::TurnAttempt;

pub struct FirstTurnWorkerContext<Auth> {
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
    fn next_zero_proof(&self) -> Option<WorkerZeroProof> {
        let next = |value: u64| value.checked_add(1);
        let previous = self
            .zero_sequence
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, next);
        Some(WorkerZeroProof {
            owner: self.owner.clone(),
            token: next(previous.ok()?)?,
        })
    }
}

pub(crate) enum FirstTurnWorkerState<H: HarnessProcess> {
    Idle(Box<CompletedActivationDriverParts<H>>),
    Prepared {
        turn: Box<PreparedActivationTurn<H>>,
        prompt: sage_acp_core::Prompt,
        access_mode: sage_acp_protocol::access_mode::SessionAccessMode,
    },
    Active(Box<PreparedProcessWrite<H>>),
    Reusable(Box<CompletedDriverParts<H>>),
    Closing(Box<ClosingSession<H>>),
    Closed,
    Recovery(FirstTurnWorkerRecovery<H>),
}

pub(crate) enum FirstTurnWorkerRecovery<H: HarnessProcess> {
    Halted(Box<RetainedRecoveryGuard<H>>),
    Turn(Box<TurnAttempt<H>>),
    Closing(Box<ClosingSession<H>>),
}

impl<H: HarnessProcess> FirstTurnWorkerState<H> {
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
            Self::Closing(stage) | Self::Recovery(FirstTurnWorkerRecovery::Closing(stage)) => {
                boxed(|| stage.handle(context, envelope)).await
            }
            Self::Recovery(FirstTurnWorkerRecovery::Turn(turn)) => {
                boxed(|| turn.handle(context, envelope)).await
            }
            Self::Recovery(FirstTurnWorkerRecovery::Halted(guard)) => {
                tracing::warn!(
                    recovery_phase = guard.phase(),
                    "ACP worker rejected command while halted in recovery"
                );
                envelope.reject(HostError::RecoveryRequired);
                Self::Recovery(FirstTurnWorkerRecovery::Halted(guard))
            }
            Self::Closed => {
                if matches!(envelope.command, WorkerCommand::Shutdown) {
                    envelope.respond(Ok(WorkerReply::Unit));
                } else {
                    envelope.reject(HostError::Closed);
                }
                Self::Closed
            }
        }
    }
}

impl<H: HarnessProcess> FirstTurnWorkerState<H> {
    pub(crate) async fn save_and_stop_unfinished_turn(&mut self) {
        if let Self::Active(active) = self
            && !active.has_durable_terminal()
        {
            let _ = active.turn.driver.commit_unfinished_replies().await;
            active.stop_unfinished_turn().await;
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
            Self::Closing(_) | Self::Closed => true,
            Self::Recovery(_) => false,
        }
    }

    pub(crate) async fn park_after_zero(&mut self, token: sage_acp_core::ZeroProcessToken) {
        match self {
            Self::Reusable(parts) => parts.park_after_zero(token).await,
            Self::Closing(stage) | Self::Recovery(FirstTurnWorkerRecovery::Closing(stage)) => {
                stage.park_after_zero(token).await;
            }
            Self::Active(active) if active.has_durable_terminal() => {
                active.park_after_zero(token).await;
            }
            _ => {}
        }
    }
}

#[inline(never)]
pub(in crate::process_driver) fn boxed<F: std::future::Future>(
    make: impl FnOnce() -> F,
) -> std::pin::Pin<Box<F>> {
    Box::pin(make())
}
