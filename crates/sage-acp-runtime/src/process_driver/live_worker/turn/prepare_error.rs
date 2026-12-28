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
    if let Some(refusal) = passing_refusal(&failure) {
        tracing::info!(error = ?failure.error, "ACP worker refused a message before recording it");
        responder.respond(Err(refusal));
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

/// The answer to a message that was refused before anything was recorded and that can be sent
/// again to the same agent. Any other refusal needs a new start, such as after an undone turn.
fn passing_refusal<P>(failure: &PrepareTurnFailure<P>) -> Option<HostError> {
    if failure.recovery.is_some() {
        return None;
    }
    match &failure.error {
        PrepareTurnError::Prepare(CoordinatorError::Intent) => Some(HostError::Intent),
        PrepareTurnError::Prepare(CoordinatorError::Journal(JournalError::Store(
            StoreError::RepositoryBusy(pause),
        ))) => Some(HostError::RepositoryBusy(*pause)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_message_that_can_be_sent_again_leaves_the_agent_running() {
        let undone = JournalError::Store(StoreError::Conflict("sessionEpoch"));
        for (error, answer) in [
            (CoordinatorError::Intent, Some(HostError::Intent)),
            (CoordinatorError::Journal(undone), None),
        ] {
            let failure = PrepareTurnFailure {
                parts: (),
                recovery: None,
                error: PrepareTurnError::Prepare(error),
            };
            assert_eq!(passing_refusal(&failure), answer);
        }
    }
}
