use crate::acp::{
    bindings::adapter::{HarnessAdapter, ResourceMapper},
    runtime::{HostError, SqliteAdapterBatchJournal},
};

use super::super::{
    CoordinatorZeroToken, PreparedProcessWrite, PreparedWriteError, ProcessTreeControl,
    StdinTransport, WorkerEnvelope,
};
use super::{FirstTurnWorkerRecovery, FirstTurnWorkerState};

pub(super) fn map_write(error: &PreparedWriteError) -> HostError {
    match error {
        PreparedWriteError::Intent | PreparedWriteError::Fence(_) => HostError::Intent,
        PreparedWriteError::Driver(super::super::DriverError::Refused(
            crate::acp::runtime::NonfatalRefusal::SignIn,
        )) => HostError::SignInRequired,
        PreparedWriteError::Coordinator(_) | PreparedWriteError::Driver(_) => {
            HostError::RecoveryRequired
        }
    }
}

// Recovery owns this already-boxed typestate; unboxing and reboxing it at the
// caller would add churn without reducing the bounded live-state footprint.
#[allow(
    clippy::boxed_local,
    clippy::type_complexity,
    reason = "forwards the caller's boxed failure and spells out its generic driver types"
)]
pub(super) fn retain_active_after_write_error<A, R, T, C>(
    failure: Box<
        super::super::PreparedWriteFailure<
            PreparedProcessWrite<A, SqliteAdapterBatchJournal, R, T, C>,
        >,
    >,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<A, R, T, C>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
    C::ZeroProof: CoordinatorZeroToken,
{
    envelope.respond(Err(map_write(&failure.error)));
    let active = if durable_commit_unknown(&failure.error) {
        failure.state.mark_durable_mutation_unknown()
    } else {
        failure.state
    };
    FirstTurnWorkerState::Active(Box::new(active))
}

#[allow(
    clippy::type_complexity,
    reason = "spells out the generic driver types used only at this site"
)]
pub(super) fn classify_begin_send_failure<A, R, T, C>(
    failure: Box<
        super::super::PreparedWriteFailure<
            PreparedProcessWrite<A, SqliteAdapterBatchJournal, R, T, C>,
        >,
    >,
    owner: sage_acp_protocol::scheduler::RuntimeOwner,
    turn_id: sage_acp_protocol::contract::SageTurnId,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<A, R, T, C>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
    C::ZeroProof: CoordinatorZeroToken,
{
    envelope.respond(Err(map_write(&failure.error)));
    if failure.state.projection_retry_pending() {
        FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::BeginSend {
            failure,
            owner,
            turn_id,
        }))
    } else if definitely_uncommitted(&failure.error) {
        FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::BeginSendRetry {
            failure,
            owner,
            turn_id,
        }))
    } else {
        let active = if durable_commit_unknown(&failure.error) {
            failure.state.mark_durable_mutation_unknown()
        } else {
            failure.state
        };
        FirstTurnWorkerState::Active(Box::new(active))
    }
}

#[allow(
    clippy::type_complexity,
    reason = "spells out the generic driver types used only at this site"
)]
pub(super) fn classify_observe_failure<A, R, T, C>(
    failure: Box<
        super::super::PreparedWriteFailure<
            PreparedProcessWrite<A, SqliteAdapterBatchJournal, R, T, C>,
        >,
    >,
    owner: sage_acp_protocol::scheduler::RuntimeOwner,
    turn_id: sage_acp_protocol::contract::SageTurnId,
    observation: crate::acp::store::SendObservation,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<A, R, T, C>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
    C::ZeroProof: CoordinatorZeroToken,
{
    envelope.respond(Err(map_write(&failure.error)));
    if failure.state.projection_retry_pending() {
        FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::Observe {
            failure,
            owner,
            turn_id,
            observation,
        }))
    } else if definitely_uncommitted(&failure.error) {
        FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::ObserveRetry {
            failure,
            owner,
            turn_id,
            observation,
        }))
    } else {
        let active = if durable_commit_unknown(&failure.error) {
            failure.state.mark_durable_mutation_unknown()
        } else {
            failure.state
        };
        FirstTurnWorkerState::Active(Box::new(active))
    }
}

fn definitely_uncommitted(error: &PreparedWriteError) -> bool {
    matches!(
        error,
        PreparedWriteError::Coordinator(crate::acp::runtime::CoordinatorError::Journal(
            crate::acp::runtime::JournalError::Capacity { .. }
                | crate::acp::runtime::JournalError::Deadline
        ))
    )
}

pub(super) fn durable_commit_unknown(error: &PreparedWriteError) -> bool {
    matches!(
        error,
        PreparedWriteError::Coordinator(crate::acp::runtime::CoordinatorError::Journal(
            crate::acp::runtime::JournalError::Store(crate::acp::store::StoreError::CommitUnknown)
        ))
    )
}
