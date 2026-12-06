use crate::runtime::{
    CoordinatorActivationJournal, CoordinatorError, HostError, JournalError, PrepareRecovery,
    SessionTreeLease, SqliteAdapterBatchJournal,
};
use sage_acp_core::adapter::{HarnessAdapter, ResourceMapper};
use sage_acp_store::store::StoreError;

use super::super::super::{
    CompletedActivationDriverParts, CompletedDriverParts, CoordinatorZeroToken,
    FirstTurnBindFailure, PrepareActivationTurnError, PrepareActivationTurnFailure,
    PrepareDriverTurnError, PrepareDriverTurnFailure, ProcessTreeControl, StdinTransport,
    worker_command::WorkerResponder,
};
use super::super::{FirstTurnWorkerRecovery, FirstTurnWorkerState, RetainedRecoveryGuard};

type ReusableParts<A, R, T, C> =
    CompletedDriverParts<A, SqliteAdapterBatchJournal, R, T, C, SessionTreeLease>;
type ActivationParts<A, R, T, C> =
    CompletedActivationDriverParts<A, CoordinatorActivationJournal, R, T, C>;

pub(super) fn settle_first<A, R, T, C>(
    failure: PrepareActivationTurnFailure<ActivationParts<A, R, T, C>>,
    responder: WorkerResponder,
) -> FirstTurnWorkerState<A, R, T, C>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
    C::ZeroProof: CoordinatorZeroToken,
{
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

pub(super) fn settle_next<A, R, T, C>(
    failure: Box<PrepareDriverTurnFailure<ReusableParts<A, R, T, C>>>,
    responder: WorkerResponder,
) -> FirstTurnWorkerState<A, R, T, C>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
    C::ZeroProof: CoordinatorZeroToken,
{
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

pub(super) fn settle_bind<A, R, T, C>(
    failure: FirstTurnBindFailure<A, R, T, C>,
    responder: WorkerResponder,
) -> FirstTurnWorkerState<A, R, T, C>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
    C::ZeroProof: CoordinatorZeroToken,
{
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
) -> Option<sage_acp_store::store::repository_pause::RepositoryPause> {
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
