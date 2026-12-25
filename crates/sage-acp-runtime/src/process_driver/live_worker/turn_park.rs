use crate::ProcessTreeControl;
use crate::{CoordinatorZeroToken, HostError};

use super::super::{
    CompletedDriverParts, HarnessProcess, PreparedProcessWrite, ReusableCloseBeginState,
    WorkerCommand, WorkerEnvelope, WorkerReply, WorkerZeroProof, worker_command::WorkerResponder,
};
use super::{FirstTurnWorkerContext, FirstTurnWorkerRecovery, FirstTurnWorkerState};

pub(super) async fn begin_reusable<H: HarnessProcess>(
    parts: Box<CompletedDriverParts<H>>,
    responder: WorkerResponder,
) -> FirstTurnWorkerState<H> {
    if !matches!(
        parts.terminal_cursor().state(),
        sage_acp_protocol::lifecycle::TurnState::Completed
    ) {
        responder.respond(Err(HostError::State));
        return FirstTurnWorkerState::Reusable(parts);
    }
    match ReusableCloseBeginState::begin_park(*parts).await {
        Ok(closing) => {
            responder.respond(Ok(WorkerReply::Unit));
            FirstTurnWorkerState::ReusableDraining(Box::new(closing))
        }
        Err(failure) => {
            responder.respond(Err(super::map_close(&failure.error)));
            FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::ReusableBegin(
                failure,
            )))
        }
    }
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
        .filter(|cursor| cursor.state() == sage_acp_protocol::lifecycle::TurnState::Completed)
        .cloned()
    else {
        envelope.reject(HostError::State);
        return FirstTurnWorkerState::Active(Box::new(active));
    };
    let owner = context.owner.clone();
    super::turn_handoff::accept_terminal_once(active, owner, cursor, context, envelope).await
}

pub(super) async fn wait_zero_active<H: HarnessProcess, Auth>(
    mut active: PreparedProcessWrite<H>,
    context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    let WorkerCommand::WaitZero { owner } = &envelope.command else {
        envelope.reject(HostError::Intent);
        return FirstTurnWorkerState::Active(Box::new(active));
    };
    if owner != &context.owner || !active.has_durable_terminal() {
        envelope.reject(HostError::Intent);
        return FirstTurnWorkerState::Active(Box::new(active));
    }
    let Some(token) = context.next_zero_token() else {
        envelope.reject(HostError::RecoveryRequired);
        return FirstTurnWorkerState::Active(Box::new(active));
    };
    let receipt = match WorkerZeroProof::new(context.owner.clone(), token) {
        Ok(receipt) => receipt,
        Err(_) => {
            envelope.reject(HostError::RecoveryRequired);
            return FirstTurnWorkerState::Active(Box::new(active));
        }
    };
    match active.turn.driver.control.wait_zero() {
        Ok((_exit, native)) => {
            if !active
                .turn
                .driver
                .latest_durable_turn_cursor()
                .is_some_and(|cursor| {
                    cursor.state() == sage_acp_protocol::lifecycle::TurnState::Completed
                })
            {
                envelope.respond(Ok(WorkerReply::Zero(receipt)));
                return FirstTurnWorkerState::Active(Box::new(active));
            }
            let Ok(proof) = native.try_into_coordinator_proof(context.owner.clone()) else {
                envelope.reject(HostError::RecoveryRequired);
                return FirstTurnWorkerState::Active(Box::new(active));
            };
            let Some(lease) = active.turn.driver.lease.as_mut() else {
                envelope.reject(HostError::RecoveryRequired);
                return FirstTurnWorkerState::Active(Box::new(active));
            };
            let Ok(exit_kind) =
                sage_acp_protocol::contract::RequiredText::new("exitKind", "hostShutdown")
            else {
                envelope.reject(HostError::RecoveryRequired);
                return FirstTurnWorkerState::Active(Box::new(active));
            };
            match lease
                .park_after_zero_process(
                    sage_acp_store::ParkSessionCommand {
                        project_id: context.owner.project_id.clone(),
                        chat_id: context.owner.chat_id.clone(),
                        session_id: context.owner.session_id.clone(),
                        runtime_epoch: context.owner.runtime_epoch,
                        exit_kind,
                        now_millis: sage_core::time::now_millis(),
                    },
                    proof,
                )
                .await
            {
                Ok(_) => {
                    envelope.respond(Ok(WorkerReply::Zero(receipt)));
                    FirstTurnWorkerState::Active(Box::new(active))
                }
                Err(_) => {
                    envelope.reject(HostError::RecoveryRequired);
                    FirstTurnWorkerState::Active(Box::new(active))
                }
            }
        }
        Err(_) => {
            envelope.reject(HostError::RecoveryRequired);
            FirstTurnWorkerState::Active(Box::new(active))
        }
    }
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
