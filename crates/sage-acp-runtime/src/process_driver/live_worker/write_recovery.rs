use crate::HostError;

use super::super::{HarnessProcess, PreparedProcessWrite, PreparedWriteError, WorkerEnvelope};
use super::{FirstTurnWorkerRecovery, FirstTurnWorkerState};

pub(super) fn map_write(error: &PreparedWriteError) -> HostError {
    match error {
        PreparedWriteError::Intent | PreparedWriteError::Fence(_) => HostError::Intent,
        PreparedWriteError::Driver(super::super::DriverError::Refused(
            crate::NonfatalRefusal::SignIn,
        )) => HostError::SignInRequired,
        PreparedWriteError::Coordinator(_) | PreparedWriteError::Driver(_) => {
            HostError::RecoveryRequired
        }
    }
}

#[expect(
    clippy::boxed_local,
    reason = "forwards the caller's boxed failure and spells out its generic driver types"
)]
pub(super) fn retain_active_after_write_error<H: HarnessProcess>(
    failure: Box<super::super::PreparedWriteFailure<PreparedProcessWrite<H>>>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    envelope.respond(Err(map_write(&failure.error)));
    let active = if durable_commit_unknown(&failure.error) {
        failure.state.mark_durable_mutation_unknown()
    } else {
        failure.state
    };
    FirstTurnWorkerState::Active(Box::new(active))
}

pub(super) fn classify_begin_send_failure<H: HarnessProcess>(
    failure: Box<super::super::PreparedWriteFailure<PreparedProcessWrite<H>>>,
    owner: sage_acp_protocol::scheduler::RuntimeOwner,
    turn_id: sage_acp_protocol::contract::SageTurnId,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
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

pub(super) fn classify_observe_failure<H: HarnessProcess>(
    failure: Box<super::super::PreparedWriteFailure<PreparedProcessWrite<H>>>,
    owner: sage_acp_protocol::scheduler::RuntimeOwner,
    turn_id: sage_acp_protocol::contract::SageTurnId,
    observation: sage_acp_store::SendObservation,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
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
        PreparedWriteError::Coordinator(crate::CoordinatorError::Journal(
            crate::JournalError::Capacity { .. } | crate::JournalError::Deadline
        ))
    )
}

pub(super) fn durable_commit_unknown(error: &PreparedWriteError) -> bool {
    matches!(
        error,
        PreparedWriteError::Coordinator(crate::CoordinatorError::Journal(
            crate::JournalError::Store(sage_acp_store::StoreError::CommitUnknown)
        ))
    )
}
