use crate::{
    CoordinatorError, HostError, JournalError, PreparedProcessWrite, PreparedWriteError,
    ProjectIntentAuthority,
};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{SendObservation, StoreError};

use super::{FirstTurnWorkerContext, HarnessProcess};

pub(super) async fn reconcile<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    active: &mut PreparedProcessWrite<H>,
    context: &FirstTurnWorkerContext<Auth>,
) {
    if active.steer_pending() {
        active.reject_steer(HostError::SteerOutcomeUnknown);
    }
    if active.turn.driver.take_durable_mutation_unknown() {
        active.mark_durable_mutation_unknown();
    }
    if reconcile_unknown(active, context).await.is_err() {
        return;
    }
    let dispatch = &active.turn.dispatch;
    let process_lost = !dispatch.is_terminal()
        || (matches!(
            dispatch.state(),
            TurnState::DeliveryUnknown | TurnState::Interrupted
        ) && active.turn.driver.terminal_outcome().is_some());
    if process_lost
        && let Err(error) = active
            .observe(SendObservation::ProcessLost, context.clock.now_millis())
            .await
        && commit_unknown(&error)
    {
        active.mark_durable_mutation_unknown();
        let _ = reconcile_unknown(active, context).await;
    }
}

async fn reconcile_unknown<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    active: &mut PreparedProcessWrite<H>,
    context: &FirstTurnWorkerContext<Auth>,
) -> Result<(), PreparedWriteError> {
    if active.durable_mutation_unknown() {
        active
            .reconcile_durable_mutation_unknown(context.clock.now_millis())
            .await?;
    }
    Ok(())
}

pub(in crate::process_driver) fn commit_unknown(error: &PreparedWriteError) -> bool {
    matches!(
        error,
        PreparedWriteError::Coordinator(CoordinatorError::Journal(JournalError::Store(
            StoreError::CommitUnknown
        )))
    )
}
