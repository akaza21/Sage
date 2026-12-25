use crate::{CoordinatorError, HostError, JournalError, PrepareRecovery};
use sage_acp_store::StoreError;

use super::super::super::{
    CompletedActivationDriverParts, CompletedDriverParts, FirstTurnBindFailure, HarnessProcess,
    PrepareTurnError, PrepareTurnFailure, worker_command::WorkerResponder,
};
use super::super::{FirstTurnWorkerRecovery, FirstTurnWorkerState, RetainedRecoveryGuard};

pub(super) fn settle_first<H: HarnessProcess>(
    failure: PrepareTurnFailure<CompletedActivationDriverParts<H>>,
    responder: WorkerResponder,
) -> FirstTurnWorkerState<H> {
    tracing::warn!(
        error = %failure.error,
        recovery_kind = failure.recovery.as_ref().map(PrepareRecovery::kind),
        "ACP worker halted after failing to prepare first Turn"
    );
    responder.respond(Err(HostError::RecoveryRequired));
    FirstTurnWorkerState::Recovery(FirstTurnWorkerRecovery::Halted(Box::new(
        RetainedRecoveryGuard::from_activation(
            "first-turn-prepare",
            failure.parts,
            failure.recovery,
        ),
    )))
}

pub(super) fn settle_next<H: HarnessProcess>(
    failure: Box<PrepareTurnFailure<CompletedDriverParts<H>>>,
    responder: WorkerResponder,
) -> FirstTurnWorkerState<H> {
    if let Some(pause) = repository_busy(&failure) {
        responder.respond(Err(HostError::RepositoryBusy(pause)));
        return FirstTurnWorkerState::Reusable(Box::new(failure.parts));
    }
    tracing::warn!(
        error = %failure.error,
        recovery_kind = failure.recovery.as_ref().map(PrepareRecovery::kind),
        "ACP worker halted after failing to prepare reusable Turn"
    );
    responder.respond(Err(HostError::RecoveryRequired));
    FirstTurnWorkerState::Recovery(FirstTurnWorkerRecovery::Halted(Box::new(
        RetainedRecoveryGuard::from_driver("next-turn-prepare", failure.parts, failure.recovery),
    )))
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
