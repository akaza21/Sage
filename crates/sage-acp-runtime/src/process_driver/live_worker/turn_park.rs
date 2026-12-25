use sage_acp_protocol::lifecycle::TurnState;

use crate::ProcessTreeControl;
use crate::{CoordinatorZeroToken, HostError};

use super::super::{
    CompletedDriverParts, HarnessProcess, PreparedProcessWrite, ReusableCloseBeginState,
    WorkerCommand, WorkerEnvelope, WorkerReply, WorkerZeroProof, worker_command::WorkerResponder,
};
use super::{ClosingStage, FirstTurnWorkerContext, FirstTurnWorkerState};

pub(super) async fn begin_reusable<H: HarnessProcess>(
    parts: Box<CompletedDriverParts<H>>,
    responder: WorkerResponder,
) -> FirstTurnWorkerState<H> {
    if !matches!(parts.terminal_cursor().state(), TurnState::Completed) {
        responder.respond(Err(HostError::State));
        return FirstTurnWorkerState::Reusable(parts);
    }
    super::closing::begun(
        ReusableCloseBeginState::begin_park(*parts).await,
        responder,
        ClosingStage::ReusableDraining,
        ClosingStage::ReusableBegin,
    )
}

pub(super) async fn accept_latest_completed<H: HarnessProcess, Auth>(
    active: PreparedProcessWrite<H>,
    context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    let Some(cursor) = active
        .turn
        .driver
        .latest_durable_turn_cursor()
        .filter(|cursor| cursor.state() == TurnState::Completed)
        .cloned()
    else {
        envelope.reject(HostError::State);
        return FirstTurnWorkerState::Active(Box::new(active));
    };
    super::turn_handoff::accept_terminal_once(active, cursor, context, envelope).await
}

pub(super) async fn wait_zero_active<H: HarnessProcess, Auth>(
    mut active: Box<PreparedProcessWrite<H>>,
    context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    let reply = match &envelope.command {
        WorkerCommand::WaitZero { owner }
            if owner == &context.owner && active.has_durable_terminal() =>
        {
            converge_zero(&mut active, context).await
        }
        _ => Err(HostError::Intent),
    };
    envelope.respond(reply.map(WorkerReply::Zero));
    FirstTurnWorkerState::Active(active)
}

async fn converge_zero<H: HarnessProcess, Auth>(
    active: &mut PreparedProcessWrite<H>,
    context: &FirstTurnWorkerContext<Auth>,
) -> Result<WorkerZeroProof, HostError> {
    let recovery = HostError::RecoveryRequired;
    let token = context.next_zero_token().ok_or(recovery.clone())?;
    let receipt =
        WorkerZeroProof::new(context.owner.clone(), token).map_err(|_| recovery.clone())?;
    let driver = &mut active.turn.driver;
    let (_exit, native) = driver.control.wait_zero().map_err(|_| recovery.clone())?;
    let completed = driver
        .latest_durable_turn_cursor()
        .is_some_and(|cursor| cursor.state() == TurnState::Completed);
    if completed {
        let proof = native
            .try_into_coordinator_proof(context.owner.clone())
            .map_err(|_| recovery.clone())?;
        let lease = driver.lease.as_mut().ok_or(recovery.clone())?;
        lease
            .park_after_shutdown(proof)
            .await
            .map_err(|_| recovery)?;
    }
    Ok(receipt)
}

pub(super) fn park_after_zero_active<H: HarnessProcess, Auth>(
    mut active: PreparedProcessWrite<H>,
    context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    let WorkerCommand::ParkAfterZero { owner } = &envelope.command else {
        envelope.reject(HostError::Intent);
        return FirstTurnWorkerState::Active(Box::new(active));
    };
    if owner != &context.owner || !active.has_durable_terminal() {
        envelope.reject(HostError::Intent);
        return FirstTurnWorkerState::Active(Box::new(active));
    }
    active.settle_steer();
    envelope.respond(Ok(WorkerReply::Unit));
    FirstTurnWorkerState::Closed
}
