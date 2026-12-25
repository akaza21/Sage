use crate::{
    CoordinatorError, HostError, JournalError, PreparedWriteError, ProjectIntentAuthority,
};
use sage_acp_store::{SendObservation, StoreError};

use super::{FirstTurnWorkerContext, FirstTurnWorkerState, HarnessProcess, RunnerExit, failed};
use crate::PreparedProcessWrite;

pub(super) async fn reconcile<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    mut active: PreparedProcessWrite<H>,
    context: &FirstTurnWorkerContext<Auth>,
) -> RunnerExit<H> {
    if active.steer_pending() {
        active.reject_steer(HostError::SteerOutcomeUnknown);
    }
    if active.turn.driver.take_durable_mutation_unknown() {
        active = active.mark_durable_mutation_unknown();
    }
    active = match reconcile_unknown(active, context).await {
        Ok(active) => active,
        Err(active) => return fail(active),
    };
    if !active.turn.dispatch.is_terminal()
        || (matches!(
            active.turn.dispatch.state(),
            sage_acp_protocol::lifecycle::TurnState::DeliveryUnknown
                | sage_acp_protocol::lifecycle::TurnState::Interrupted
        ) && active.turn.driver.terminal_outcome().is_some())
    {
        active = match active
            .observe(SendObservation::ProcessLost, context.clock.now_millis())
            .await
        {
            Ok(active) => active,
            Err(failure) if commit_unknown(&failure.error) => {
                let active = failure.state.mark_durable_mutation_unknown();
                match reconcile_unknown(active, context).await {
                    Ok(active) => active,
                    Err(active) => return fail(active),
                }
            }
            Err(failure) => return fail(failure.state),
        };
    }
    fail(active)
}

async fn reconcile_unknown<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    active: PreparedProcessWrite<H>,
    context: &FirstTurnWorkerContext<Auth>,
) -> Result<PreparedProcessWrite<H>, PreparedProcessWrite<H>> {
    if !active.durable_mutation_unknown() {
        return Ok(active);
    }
    active
        .reconcile_durable_mutation_unknown(context.clock.now_millis())
        .await
        .map(|(active, _)| active)
        .map_err(|failure| failure.state)
}

fn fail<H: HarnessProcess>(active: PreparedProcessWrite<H>) -> RunnerExit<H> {
    failed(FirstTurnWorkerState::Active(Box::new(active)))
}

fn commit_unknown(error: &PreparedWriteError) -> bool {
    matches!(
        error,
        PreparedWriteError::Coordinator(CoordinatorError::Journal(JournalError::Store(
            StoreError::CommitUnknown
        )))
    )
}
