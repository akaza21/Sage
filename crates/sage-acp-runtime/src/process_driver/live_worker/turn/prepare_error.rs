use crate::{CoordinatorError, HostError, JournalError, PrepareRecovery};
use sage_acp_store::StoreError;

use super::super::super::{
    CompletedActivationDriverParts, CompletedDriverParts, FirstTurnBindFailure, HarnessProcess,
    PrepareActivationTurnError, PrepareActivationTurnFailure, PrepareDriverTurnError,
    PrepareDriverTurnFailure, worker_command::WorkerResponder,
};
use super::super::{FirstTurnWorkerRecovery, FirstTurnWorkerState, RetainedRecoveryGuard};

type ReusableParts<H> = CompletedDriverParts<H>;
type ActivationParts<H> = CompletedActivationDriverParts<H>;

pub(super) fn settle_first<H: HarnessProcess>(
    failure: PrepareActivationTurnFailure<ActivationParts<H>>,
    responder: WorkerResponder,
) -> FirstTurnWorkerState<H> {
    let reply = Err(map_prepare(&failure.error));
    tracing::warn!(
        error = %failure.error,
        recovery_kind = failure.recovery.as_ref().map(PrepareRecovery::kind),
        "ACP worker halted after failing to prepare first Turn"
    );
    responder.respond(reply);
    FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::Halted(Box::new(
        RetainedRecoveryGuard::from_activation_prepare("first-turn-prepare", failure),
    ))))
}

pub(super) fn settle_next<H: HarnessProcess>(
    failure: Box<PrepareDriverTurnFailure<ReusableParts<H>>>,
    responder: WorkerResponder,
) -> FirstTurnWorkerState<H> {
    if let Some(pause) = repository_busy(&failure) {
        responder.respond(Err(HostError::RepositoryBusy(pause)));
        return FirstTurnWorkerState::Reusable(Box::new(failure.parts));
    }
    let failure = *failure;
    let reply = Err(map_prepare_next(&failure.error));
    tracing::warn!(
        error = %failure.error,
        recovery_kind = failure.recovery.as_ref().map(PrepareRecovery::kind),
        "ACP worker halted after failing to prepare reusable Turn"
    );
    responder.respond(reply);
    FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::Halted(Box::new(
        RetainedRecoveryGuard::from_driver_prepare("next-turn-prepare", failure),
    ))))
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
    FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::Halted(Box::new(
        failure.retained,
    ))))
}

fn map_prepare(error: &PrepareActivationTurnError) -> HostError {
    match error {
        PrepareActivationTurnError::Duplicate
        | PrepareActivationTurnError::Identity
        | PrepareActivationTurnError::Prepare(_) => HostError::RecoveryRequired,
    }
}

fn map_prepare_next(error: &PrepareDriverTurnError) -> HostError {
    match error {
        PrepareDriverTurnError::Duplicate
        | PrepareDriverTurnError::Identity
        | PrepareDriverTurnError::MissingLease
        | PrepareDriverTurnError::Prepare(_)
        | PrepareDriverTurnError::Rebind(_) => HostError::RecoveryRequired,
    }
}

fn repository_busy<P>(
    failure: &PrepareDriverTurnFailure<P>,
) -> Option<sage_acp_store::RepositoryPause> {
    if failure.recovery.is_some() {
        return None;
    }
    match failure.error {
        PrepareDriverTurnError::Prepare(CoordinatorError::Journal(JournalError::Store(
            StoreError::RepositoryBusy(pause),
        ))) => Some(pause),
        _ => None,
    }
}
