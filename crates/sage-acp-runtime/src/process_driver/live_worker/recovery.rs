use crate::{HostCancelIntent, HostError, ProjectIntentAuthority};

use super::super::{
    HarnessProcess, PreparedProcessWrite, PreparedWriteError, WorkerCommand, WorkerEnvelope,
    WorkerReply,
};
use super::write_recovery::map_write;
use super::write_recovery::{
    classify_begin_send_failure, classify_observe_failure, durable_commit_unknown,
};
use super::{FirstTurnWorkerContext, FirstTurnWorkerRecovery, FirstTurnWorkerState, boxed};

pub(super) async fn handle_begin_send<H: HarnessProcess, Auth>(
    active: PreparedProcessWrite<H>,
    owner: sage_acp_protocol::scheduler::RuntimeOwner,
    turn_id: sage_acp_protocol::contract::SageTurnId,
    context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    if !matches!(
        &envelope.command,
        WorkerCommand::DispatchPrompt {
            owner: candidate_owner,
            turn_id: candidate_turn,
        } if candidate_owner == &owner && candidate_turn == &turn_id
    ) {
        envelope.reject(HostError::RecoveryRequired);
        return FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::BeginSend {
            failure: Box::new(super::super::PreparedWriteFailure {
                state: active,
                error: PreparedWriteError::Intent,
            }),
            owner,
            turn_id,
        }));
    }
    match active
        .retry_send_projection(context.clock.now_millis())
        .await
    {
        Ok((active, write)) => {
            envelope.respond(Ok(WorkerReply::Write(write)));
            FirstTurnWorkerState::Active(Box::new(active))
        }
        Err(failure) => {
            envelope.respond(Err(map_write(&failure.error)));
            FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::BeginSend {
                failure,
                owner,
                turn_id,
            }))
        }
    }
}

pub(super) async fn handle_begin_send_retry<H: HarnessProcess, Auth>(
    active: PreparedProcessWrite<H>,
    owner: sage_acp_protocol::scheduler::RuntimeOwner,
    turn_id: sage_acp_protocol::contract::SageTurnId,
    context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    if !matches!(
        &envelope.command,
        WorkerCommand::DispatchPrompt {
            owner: candidate_owner,
            turn_id: candidate_turn,
        } if candidate_owner == &owner && candidate_turn == &turn_id
    ) {
        envelope.reject(HostError::RecoveryRequired);
        return FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::BeginSendRetry {
            failure: Box::new(super::super::PreparedWriteFailure {
                state: active,
                error: PreparedWriteError::Intent,
            }),
            owner,
            turn_id,
        }));
    }
    match active.dispatch_once(context.clock.now_millis()).await {
        Ok((active, write)) => {
            envelope.respond(Ok(WorkerReply::Write(write)));
            FirstTurnWorkerState::Active(Box::new(active))
        }
        Err(failure) => classify_begin_send_failure(failure, owner, turn_id, envelope),
    }
}

pub(super) async fn handle_terminal<H: HarnessProcess, Auth>(
    active: PreparedProcessWrite<H>,
    owner: sage_acp_protocol::scheduler::RuntimeOwner,
    cursor: sage_acp_store::AdapterTurnCursor,
    context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    if !matches!(
        &envelope.command,
        WorkerCommand::AcceptTerminal {
            owner: candidate_owner,
            cursor: candidate_cursor,
        } if candidate_owner == &owner && candidate_cursor == &cursor
    ) {
        envelope.reject(HostError::RecoveryRequired);
        return FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::Terminal {
            failure: Box::new(super::super::PreparedWriteFailure {
                state: active,
                error: PreparedWriteError::Intent,
            }),
            owner,
            cursor,
        }));
    }
    super::turn_handoff::accept_terminal_once(active, owner, cursor, context, envelope).await
}

pub(super) fn handle_observe<H: HarnessProcess>(
    active: PreparedProcessWrite<H>,
    owner: sage_acp_protocol::scheduler::RuntimeOwner,
    turn_id: sage_acp_protocol::contract::SageTurnId,
    observation: sage_acp_store::SendObservation,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    if !matches!(
        &envelope.command,
        WorkerCommand::ObserveSend {
            owner: candidate_owner,
            turn_id: candidate_turn,
            observation: candidate_observation,
        } if candidate_owner == &owner
            && candidate_turn == &turn_id
            && candidate_observation == &observation
    ) {
        envelope.reject(HostError::RecoveryRequired);
        return FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::Observe {
            failure: Box::new(super::super::PreparedWriteFailure {
                state: active,
                error: PreparedWriteError::Intent,
            }),
            owner,
            turn_id,
            observation,
        }));
    }
    match active.retry_observation_projection(observation) {
        Ok(active) => {
            envelope.respond(Ok(WorkerReply::Unit));
            FirstTurnWorkerState::Active(Box::new(active))
        }
        Err(failure) => {
            envelope.respond(Err(map_write(&failure.error)));
            FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::Observe {
                failure,
                owner,
                turn_id,
                observation,
            }))
        }
    }
}

pub(super) async fn handle_observe_retry<H: HarnessProcess, Auth>(
    active: PreparedProcessWrite<H>,
    owner: sage_acp_protocol::scheduler::RuntimeOwner,
    turn_id: sage_acp_protocol::contract::SageTurnId,
    observation: sage_acp_store::SendObservation,
    context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    if !matches!(
        &envelope.command,
        WorkerCommand::ObserveSend {
            owner: candidate_owner,
            turn_id: candidate_turn,
            observation: candidate_observation,
        } if candidate_owner == &owner
            && candidate_turn == &turn_id
            && candidate_observation == &observation
    ) {
        envelope.reject(HostError::RecoveryRequired);
        return FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::ObserveRetry {
            failure: Box::new(super::super::PreparedWriteFailure {
                state: active,
                error: PreparedWriteError::Intent,
            }),
            owner,
            turn_id,
            observation,
        }));
    }
    match active
        .observe(observation, context.clock.now_millis())
        .await
    {
        Ok(active) => {
            envelope.respond(Ok(WorkerReply::Unit));
            FirstTurnWorkerState::Active(Box::new(active))
        }
        Err(failure) => classify_observe_failure(failure, owner, turn_id, observation, envelope),
    }
}

pub(super) async fn handle_begin_cancel<H: HarnessProcess>(
    active: PreparedProcessWrite<H>,
    intent: HostCancelIntent,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    if !matches!(&envelope.command, WorkerCommand::BeginCancel(candidate) if candidate == &intent) {
        envelope.reject(HostError::RecoveryRequired);
        return FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::BeginCancel {
            failure: Box::new(super::super::PreparedWriteFailure {
                state: active,
                error: PreparedWriteError::Intent,
            }),
            intent,
        }));
    }
    match active.begin_cancel(&intent).await {
        Ok(active) => {
            envelope.respond(Ok(WorkerReply::Unit));
            FirstTurnWorkerState::Active(Box::new(active))
        }
        Err(failure) if durable_commit_unknown(&failure.error) => {
            envelope.respond(Err(map_write(&failure.error)));
            FirstTurnWorkerState::Active(Box::new(failure.state.mark_durable_mutation_unknown()))
        }
        Err(failure) => {
            envelope.respond(Err(map_write(&failure.error)));
            FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::BeginCancel {
                failure,
                intent,
            }))
        }
    }
}

pub(super) async fn handle_send<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    recovery: FirstTurnWorkerRecovery<H>,
    context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    match recovery {
        FirstTurnWorkerRecovery::BeginCancel { failure, intent } => {
            boxed(|| handle_begin_cancel(failure.state, intent, envelope)).await
        }
        FirstTurnWorkerRecovery::BeginSend {
            failure,
            owner,
            turn_id,
        } => boxed(|| handle_begin_send(failure.state, owner, turn_id, context, envelope)).await,
        FirstTurnWorkerRecovery::BeginSendRetry {
            failure,
            owner,
            turn_id,
        } => {
            boxed(|| handle_begin_send_retry(failure.state, owner, turn_id, context, envelope))
                .await
        }
        FirstTurnWorkerRecovery::Observe {
            failure,
            owner,
            turn_id,
            observation,
        } => handle_observe(failure.state, owner, turn_id, observation, envelope),
        FirstTurnWorkerRecovery::ObserveRetry {
            failure,
            owner,
            turn_id,
            observation,
        } => {
            boxed(|| {
                handle_observe_retry(
                    failure.state,
                    owner,
                    turn_id,
                    observation,
                    context,
                    envelope,
                )
            })
            .await
        }
        FirstTurnWorkerRecovery::Terminal {
            failure,
            owner,
            cursor,
        } => boxed(|| handle_terminal(failure.state, owner, cursor, context, envelope)).await,
        FirstTurnWorkerRecovery::Halted(guard) => {
            tracing::warn!(
                recovery_phase = guard.phase(),
                "ACP worker rejected command while halted in recovery"
            );
            envelope.reject(HostError::RecoveryRequired);
            FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::Halted(guard)))
        }
        retained => {
            envelope.reject(HostError::RecoveryRequired);
            FirstTurnWorkerState::Recovery(Box::new(retained))
        }
    }
}
