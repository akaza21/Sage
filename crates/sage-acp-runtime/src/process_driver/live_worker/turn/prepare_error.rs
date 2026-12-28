use crate::{CoordinatorError, HostError, JournalError};
use sage_acp_store::StoreError;

use super::super::super::{
    CompletedDriverParts, FirstTurnBindFailure, HarnessProcess, PrepareTurnError,
    PrepareTurnFailure, worker_command::WorkerResponder,
};
use super::super::{FirstTurnWorkerRecovery, FirstTurnWorkerState, RetainedRecoveryGuard, halted};

pub(super) fn settle_next<H: HarnessProcess>(
    failure: PrepareTurnFailure<CompletedDriverParts<H>>,
    responder: WorkerResponder,
) -> FirstTurnWorkerState<H> {
    if let Some(pause) = repository_busy(&failure) {
        responder.respond(Err(HostError::RepositoryBusy(pause)));
        return FirstTurnWorkerState::Reusable(Box::new(failure.parts));
    }
    if failure.nothing_recorded() {
        tracing::info!(error = ?failure.error, "ACP worker refused a message before recording it");
        responder.respond(Err(HostError::Intent));
        return FirstTurnWorkerState::Reusable(Box::new(failure.parts));
    }
    responder.respond(Err(HostError::RecoveryRequired));
    halted(
        "next-turn-prepare",
        failure,
        RetainedRecoveryGuard::from_driver,
    )
}

pub(super) fn settle_bind<H: HarnessProcess>(
    failure: FirstTurnBindFailure<H>,
    responder: WorkerResponder,
) -> FirstTurnWorkerState<H> {
    tracing::warn!(
        error = %failure.error,
        "ACP worker halted after failing to bind first prepared Turn"
    );
    responder.respond(Err(HostError::RecoveryRequired));
    FirstTurnWorkerState::Recovery(FirstTurnWorkerRecovery::Halted(Box::new(failure.retained)))
}

fn repository_busy<P>(failure: &PrepareTurnFailure<P>) -> Option<sage_acp_store::RepositoryPause> {
    if failure.recovery.is_some() {
        return None;
    }
    match failure.error {
        PrepareTurnError::Prepare(CoordinatorError::Journal(JournalError::Store(
            StoreError::RepositoryBusy(pause),
        ))) => Some(pause),
        _ => None,
    }
}
