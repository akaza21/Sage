use crate::{HostError, ProjectIntentAuthority};
use sage_acp_store::CloseSessionCommand;

use super::super::{
    HarnessProcess, IdleCloseBeginState, IdleCloseError, IdleCloseFailure, IdleClosingState,
    IdleZeroState, WorkerCommand, WorkerEnvelope, WorkerReply,
};
use super::{FirstTurnWorkerContext, FirstTurnWorkerRecovery, FirstTurnWorkerState};

pub(super) async fn handle_begin<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    state: IdleCloseBeginState<H>,
    _context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    let (command, responder) = envelope.into_parts();
    let WorkerCommand::BeginClose(command) = command else {
        responder.respond(Err(HostError::RecoveryRequired));
        return FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::IdleBegin(
            Box::new(IdleCloseFailure {
                state,
                error: IdleCloseError::Intent,
            }),
        )));
    };
    begin(state, command, responder).await
}

pub(super) async fn begin<H: HarnessProcess>(
    state: IdleCloseBeginState<H>,
    command: CloseSessionCommand,
    responder: super::super::worker_command::WorkerResponder,
) -> FirstTurnWorkerState<H> {
    match state.begin(command).await {
        Ok(closing) => {
            responder.respond(Ok(WorkerReply::Unit));
            FirstTurnWorkerState::IdleDraining(Box::new(closing))
        }
        Err(failure) => {
            responder.respond(Err(map_error(&failure.error)));
            FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::IdleBegin(failure)))
        }
    }
}

pub(super) async fn handle_draining<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    closing: Box<IdleClosingState<H>>,
    context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    let WorkerCommand::WaitZero { owner } = &envelope.command else {
        envelope.reject(HostError::State);
        return FirstTurnWorkerState::IdleDraining(closing);
    };
    if owner != closing.owner() {
        envelope.reject(HostError::Intent);
        return FirstTurnWorkerState::IdleDraining(closing);
    }
    let Some(token) = context.next_zero_token() else {
        envelope.reject(HostError::RecoveryRequired);
        return FirstTurnWorkerState::IdleDraining(closing);
    };
    match closing.converge_zero(token) {
        Ok(zero) => {
            envelope.respond(Ok(WorkerReply::Zero(zero.receipt().clone())));
            FirstTurnWorkerState::IdleZero(Box::new(zero))
        }
        Err(failure) => {
            envelope.respond(Err(map_error(&failure.error)));
            FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::IdleConverge(failure)))
        }
    }
}

pub(super) async fn handle_zero<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    zero: Box<IdleZeroState<H>>,
    _context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    let WorkerCommand::FinalizeClose { command, proof } = &envelope.command else {
        envelope.reject(HostError::State);
        return FirstTurnWorkerState::IdleZero(zero);
    };
    match zero.finalize(command, proof).await {
        Ok(()) => {
            envelope.respond(Ok(WorkerReply::Unit));
            FirstTurnWorkerState::Closed
        }
        Err(failure) => {
            envelope.respond(Err(map_error(&failure.error)));
            FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::IdleFinalize(failure)))
        }
    }
}

fn map_error(error: &IdleCloseError) -> HostError {
    match error {
        IdleCloseError::Intent => HostError::Intent,
        IdleCloseError::Activation
        | IdleCloseError::Session(_)
        | IdleCloseError::Turn(_)
        | IdleCloseError::Driver
        | IdleCloseError::Proof => HostError::RecoveryRequired,
    }
}
