use crate::{HostError, ProjectIntentAuthority};

use super::super::{
    ActiveCloseBeginState, CloseError, CloseFailure, ClosingProcessWrite, HarnessProcess,
    WorkerCommand, WorkerEnvelope, WorkerReply, ZeroCloseState,
};
use super::{FirstTurnWorkerContext, FirstTurnWorkerRecovery, FirstTurnWorkerState};

pub(super) async fn handle_begin<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    state: ActiveCloseBeginState<H>,
    _context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    if !matches!(
        &envelope.command,
        WorkerCommand::BeginClose(command) if command == state.command()
    ) {
        envelope.reject(HostError::RecoveryRequired);
        return FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::BeginClose(
            Box::new(CloseFailure {
                state,
                error: CloseError::Intent,
            }),
        )));
    }
    begin(state, envelope).await
}

pub(super) async fn begin<H: HarnessProcess>(
    state: ActiveCloseBeginState<H>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    match state.begin().await {
        Ok(closing) => {
            envelope.respond(Ok(WorkerReply::Unit));
            FirstTurnWorkerState::Draining(Box::new(closing))
        }
        Err(failure) => {
            envelope.respond(Err(super::map_close(&failure.error)));
            FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::BeginClose(failure)))
        }
    }
}

pub(super) async fn handle_draining<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    closing: Box<ClosingProcessWrite<H>>,
    context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    let WorkerCommand::WaitZero { owner } = &envelope.command else {
        envelope.reject(HostError::State);
        return FirstTurnWorkerState::Draining(closing);
    };
    if owner != &context.owner {
        envelope.reject(HostError::Intent);
        return FirstTurnWorkerState::Draining(closing);
    }
    let Some(token) = context.next_zero_token() else {
        envelope.reject(HostError::RecoveryRequired);
        return FirstTurnWorkerState::Draining(closing);
    };
    match closing
        .converge_zero(token, context.clock.now_millis())
        .await
    {
        Ok(zero) => {
            let proof = zero.receipt().clone();
            envelope.respond(Ok(WorkerReply::Zero(proof)));
            FirstTurnWorkerState::Zero(Box::new(zero))
        }
        Err(failure) => {
            envelope.respond(Err(super::map_close(&failure.error)));
            FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::Converge(failure)))
        }
    }
}

pub(super) async fn handle_zero<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    zero: Box<ZeroCloseState<H>>,
    _context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    let WorkerCommand::FinalizeClose { command, proof } = &envelope.command else {
        envelope.reject(HostError::State);
        return FirstTurnWorkerState::Zero(zero);
    };
    match zero.finalize(command, proof).await {
        Ok(closed) => {
            drop(closed);
            envelope.respond(Ok(WorkerReply::Unit));
            FirstTurnWorkerState::Closed
        }
        Err(failure) => {
            envelope.respond(Err(super::map_close(&failure.error)));
            FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::Finalize(failure)))
        }
    }
}
