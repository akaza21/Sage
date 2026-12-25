use sage_acp_protocol::lifecycle::TurnState;

use super::super::{
    ActiveCloseBeginState, CloseError, CloseFailure, ClosingProcessWrite, HarnessProcess,
    IdleCloseBeginState, IdleClosingState, IdleZeroState, ReusableCloseBeginState,
    ReusableClosingState, ReusableZeroState, WorkerCommand, WorkerEnvelope, WorkerReply,
    ZeroCloseState, worker_command::WorkerResponder,
};
use super::{FirstTurnWorkerContext, FirstTurnWorkerRecovery, FirstTurnWorkerState};
use crate::HostError;

/// How far closing a session has come, for a session with a running turn, one
/// that never had a turn, and one waiting for its next turn.
#[expect(
    clippy::large_enum_variant,
    reason = "the worker keeps the stage in a box, so the unused space of a small stage is short-lived"
)]
pub(crate) enum ClosingStage<H: HarnessProcess> {
    ActiveBegin(ActiveCloseBeginState<H>),
    ActiveDraining(ClosingProcessWrite<H>),
    ActiveZero(ZeroCloseState<H>),
    IdleBegin(IdleCloseBeginState<H>),
    IdleDraining(IdleClosingState<H>),
    IdleZero(IdleZeroState<H>),
    ReusableBegin(ReusableCloseBeginState<H>),
    ReusableDraining(ReusableClosingState<H>),
    ReusableZero(ReusableZeroState<H>),
}

impl<H: HarnessProcess> ClosingStage<H> {
    pub(super) async fn handle<Auth>(
        self,
        context: &FirstTurnWorkerContext<Auth>,
        envelope: WorkerEnvelope,
    ) -> FirstTurnWorkerState<H> {
        let (command, responder) = envelope.into_parts();
        match (self, command) {
            (Self::ActiveBegin(state), WorkerCommand::BeginClose(command))
                if command == *state.command() =>
            {
                begin_active(state, responder).await
            }
            (Self::IdleBegin(state), WorkerCommand::BeginClose(command)) => {
                begin_idle(state, command, responder).await
            }
            (Self::ReusableBegin(state), WorkerCommand::BeginClose(command))
                if command == *state.command() =>
            {
                let closing = state.begin().await;
                begun(
                    closing,
                    responder,
                    Self::ReusableDraining,
                    Self::ReusableBegin,
                )
            }
            (stage @ (Self::ActiveBegin(_) | Self::IdleBegin(_) | Self::ReusableBegin(_)), _) => {
                responder.respond(Err(HostError::RecoveryRequired));
                stage.interrupted()
            }
            (
                stage @ (Self::ActiveDraining(_)
                | Self::IdleDraining(_)
                | Self::ReusableDraining(_)),
                WorkerCommand::WaitZero { owner },
            ) => {
                if owner != context.owner {
                    return stage.refuse(HostError::Intent, responder);
                }
                let Some(token) = context.next_zero_token() else {
                    return stage.refuse(HostError::RecoveryRequired, responder);
                };
                stage
                    .wait_zero(token, context.clock.now_millis(), responder)
                    .await
            }
            (Self::ActiveZero(zero), WorkerCommand::FinalizeClose { command, proof }) => {
                let closed = zero.finalize(&command, &proof).await;
                finished(closed, responder, Self::ActiveZero)
            }
            (Self::IdleZero(zero), WorkerCommand::FinalizeClose { command, proof }) => {
                let closed = zero.finalize(&command, &proof).await;
                finished(closed, responder, Self::IdleZero)
            }
            (Self::ReusableZero(zero), WorkerCommand::FinalizeClose { command, proof }) => {
                let closed = zero.finalize(&command, &proof).await;
                finished(closed, responder, Self::ReusableZero)
            }
            (Self::ReusableZero(zero), WorkerCommand::ParkAfterZero { owner }) => {
                if owner != context.owner {
                    return Self::ReusableZero(zero).refuse(HostError::Intent, responder);
                }
                finished(zero.park().await, responder, Self::ReusableZero)
            }
            (stage, _) => stage.refuse(HostError::State, responder),
        }
    }

    async fn wait_zero(
        self,
        token: u64,
        now_millis: i64,
        responder: WorkerResponder,
    ) -> FirstTurnWorkerState<H> {
        match self {
            Self::ActiveDraining(closing) => advance(
                closing.converge_zero(token, now_millis).await,
                responder,
                |zero| WorkerReply::Zero(zero.receipt().clone()),
                Self::ActiveZero,
                Self::ActiveDraining,
            ),
            Self::IdleDraining(closing) => advance(
                closing.converge_zero(token),
                responder,
                |zero| WorkerReply::Zero(zero.receipt().clone()),
                Self::IdleZero,
                Self::IdleDraining,
            ),
            Self::ReusableDraining(closing) => advance(
                closing.converge_zero(token),
                responder,
                |zero| WorkerReply::Zero(zero.receipt().clone()),
                Self::ReusableZero,
                Self::ReusableDraining,
            ),
            stage => stage.refuse(HostError::State, responder),
        }
    }

    fn refuse(self, error: HostError, responder: WorkerResponder) -> FirstTurnWorkerState<H> {
        responder.respond(Err(error));
        FirstTurnWorkerState::Closing(Box::new(self))
    }

    fn interrupted(self) -> FirstTurnWorkerState<H> {
        FirstTurnWorkerState::Recovery(FirstTurnWorkerRecovery::Closing(Box::new(self)))
    }

    pub(super) fn terminal_state(&self) -> Option<TurnState> {
        let cursor = match self {
            Self::ReusableBegin(state) => state.terminal_cursor(),
            Self::ReusableDraining(closing) => closing.terminal_cursor(),
            Self::ReusableZero(zero) => zero.terminal_cursor(),
            _ => return None,
        };
        Some(cursor.state())
    }

    pub(super) async fn park_after_zero(&mut self, token: sage_acp_core::ZeroProcessToken) {
        match self {
            Self::ReusableBegin(state) => state.park_after_zero(token).await,
            Self::ReusableDraining(closing) => closing.park_after_zero(token).await,
            Self::ReusableZero(zero) => zero.park_after_zero(token).await,
            _ => {}
        }
    }
}

pub(super) async fn begin_active<H: HarnessProcess>(
    state: ActiveCloseBeginState<H>,
    responder: WorkerResponder,
) -> FirstTurnWorkerState<H> {
    begun(
        state.begin().await,
        responder,
        ClosingStage::ActiveDraining,
        ClosingStage::ActiveBegin,
    )
}

pub(super) async fn begin_idle<H: HarnessProcess>(
    state: IdleCloseBeginState<H>,
    command: sage_acp_store::CloseSessionCommand,
    responder: WorkerResponder,
) -> FirstTurnWorkerState<H> {
    begun(
        state.begin(command).await,
        responder,
        ClosingStage::IdleDraining,
        ClosingStage::IdleBegin,
    )
}

pub(super) fn begun<H: HarnessProcess, S, N>(
    result: Result<N, Box<CloseFailure<S>>>,
    responder: WorkerResponder,
    next: fn(N) -> ClosingStage<H>,
    retry: fn(S) -> ClosingStage<H>,
) -> FirstTurnWorkerState<H> {
    advance(result, responder, |_| WorkerReply::Unit, next, retry)
}

fn advance<H: HarnessProcess, S, N>(
    result: Result<N, Box<CloseFailure<S>>>,
    responder: WorkerResponder,
    reply: fn(&N) -> WorkerReply,
    next: fn(N) -> ClosingStage<H>,
    retry: fn(S) -> ClosingStage<H>,
) -> FirstTurnWorkerState<H> {
    match result {
        Ok(value) => {
            responder.respond(Ok(reply(&value)));
            FirstTurnWorkerState::Closing(Box::new(next(value)))
        }
        Err(failure) => interrupted(*failure, responder, retry),
    }
}

fn finished<H: HarnessProcess, S, T>(
    result: Result<T, Box<CloseFailure<S>>>,
    responder: WorkerResponder,
    retry: fn(S) -> ClosingStage<H>,
) -> FirstTurnWorkerState<H> {
    match result {
        Ok(closed) => {
            drop(closed);
            responder.respond(Ok(WorkerReply::Unit));
            FirstTurnWorkerState::Closed
        }
        Err(failure) => interrupted(*failure, responder, retry),
    }
}

fn interrupted<H: HarnessProcess, S>(
    failure: CloseFailure<S>,
    responder: WorkerResponder,
    retry: fn(S) -> ClosingStage<H>,
) -> FirstTurnWorkerState<H> {
    responder.respond(Err(match failure.error {
        CloseError::Intent => HostError::Intent,
        _ => HostError::RecoveryRequired,
    }));
    retry(failure.state).interrupted()
}
