use std::sync::Arc;

use crate::{HostError, HostPromptIntent, ProjectIntentAuthority};
use sage_acp_core::HarnessAdapter;

use super::super::{
    ActiveCloseBeginState, CompletedActivationDriverParts, CompletedDriverParts, DriverError,
    HarnessProcess, IdleCloseBeginState, PreparedActivationTurn, PreparedProcessWrite,
    ReusableCloseBeginState, WorkerCommand, WorkerEnvelope, WorkerReply,
};
use super::turn_write::{TurnAttempt, TurnStep, keep_active};
use super::{ClosingStage, FirstTurnWorkerContext, FirstTurnWorkerState, closing};

#[path = "turn/prepare_error.rs"]
mod prepare_error;

fn validate_command_prompt(
    adapter: &impl HarnessAdapter,
    intent: &HostPromptIntent,
) -> Result<(), HostError> {
    let prompt = &intent.command.prompt;
    if let Some(refusal) = adapter.prompt_refusal(prompt, intent.access_mode) {
        return Err(HostError::PromptRefused(refusal));
    }
    if let Some(revision) = prompt.command_revision {
        adapter
            .available_commands()
            .validate(revision, prompt.as_str())
            .map_err(|_| HostError::Intent)?;
    }
    Ok(())
}

pub(super) async fn handle_reusable<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    parts: Box<CompletedDriverParts<H>>,
    context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    let (command, responder) = envelope.into_parts();
    match command {
        WorkerCommand::PreparePrompt(intent) => {
            if intent.owner() != context.owner {
                responder.respond(Err(HostError::Intent));
                return FirstTurnWorkerState::Reusable(parts);
            }
            if let Err(error) = validate_command_prompt(&parts.completed.adapter, &intent) {
                responder.respond(Err(error));
                return FirstTurnWorkerState::Reusable(parts);
            }
            if !parts.completed.ready_to_bind() || parts.turn_started() {
                responder.respond(Err(HostError::Capacity));
                return FirstTurnWorkerState::Reusable(parts);
            }
            let prompt = intent.command.prompt.clone();
            match parts
                .prepare_and_bind(&context.coordinator, intent.command)
                .await
            {
                Ok(turn) => {
                    let turn_id = turn.dispatch.turn_id().clone();
                    responder.respond(Ok(WorkerReply::Prepared(turn_id)));
                    FirstTurnWorkerState::Active(Box::new(PreparedProcessWrite::new(
                        turn,
                        prompt,
                        intent.access_mode,
                    )))
                }
                Err(failure) => prepare_error::settle_next(failure, responder),
            }
        }
        WorkerCommand::AcceptLatestCompleted => {
            responder.respond(Ok(WorkerReply::Unit));
            FirstTurnWorkerState::Reusable(parts)
        }
        WorkerCommand::BeginClose(command) => closing::begun(
            ReusableCloseBeginState::new(*parts, command).begin().await,
            responder,
            ClosingStage::ReusableDraining,
            ClosingStage::ReusableBegin,
        ),
        WorkerCommand::BeginPark => super::turn_park::begin_reusable(parts, responder).await,
        _ => {
            responder.respond(Err(HostError::State));
            FirstTurnWorkerState::Reusable(parts)
        }
    }
}
pub(super) async fn handle_idle<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    parts: Box<CompletedActivationDriverParts<H>>,
    context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    let (command, responder) = envelope.into_parts();
    match command {
        WorkerCommand::PreparePrompt(intent) => {
            if intent.owner() != context.owner {
                responder.respond(Err(HostError::Intent));
                return FirstTurnWorkerState::Idle(parts);
            }
            if let Err(error) = validate_command_prompt(&parts.parts.adapter, &intent) {
                responder.respond(Err(error));
                return FirstTurnWorkerState::Idle(parts);
            }
            if !parts.ready_to_bind() || parts.parts.turn_started() {
                responder.respond(Err(HostError::Capacity));
                return FirstTurnWorkerState::Idle(parts);
            }
            let prompt = intent.command.prompt.clone();
            match parts
                .prepare_first_turn(&context.coordinator, intent.command)
                .await
            {
                Ok(turn) => {
                    let turn_id = turn.dispatch.turn_id().clone();
                    responder.respond(Ok(WorkerReply::Prepared(turn_id)));
                    FirstTurnWorkerState::Prepared {
                        turn: Box::new(turn),
                        prompt,
                        access_mode: intent.access_mode,
                    }
                }
                Err(failure) => prepare_error::settle_first(*failure, responder),
            }
        }
        WorkerCommand::BeginClose(command) => {
            closing::begin_idle(IdleCloseBeginState::activation(*parts), command, responder).await
        }
        _ => {
            responder.respond(Err(HostError::State));
            FirstTurnWorkerState::Idle(parts)
        }
    }
}

pub(super) async fn handle_prepared<H: HarnessProcess, Auth>(
    turn: Box<PreparedActivationTurn<H>>,
    prompt: sage_acp_core::Prompt,
    access_mode: sage_acp_protocol::access_mode::SessionAccessMode,
    context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    match &envelope.command {
        WorkerCommand::DispatchPrompt { owner, turn_id }
            if owner == &context.owner && turn_id == turn.dispatch.turn_id() => {}
        WorkerCommand::BeginClose(command) if command.owner == context.owner => {
            drop(prompt);
            return closing::begin_idle(
                IdleCloseBeginState::prepared(*turn),
                command.clone(),
                envelope.into_parts().1,
            )
            .await;
        }
        _ => {
            envelope.reject(HostError::Intent);
            return FirstTurnWorkerState::Prepared {
                turn,
                prompt,
                access_mode,
            };
        }
    }
    let running = match turn.bind_driver(context.journal.clone(), Arc::clone(&context.publisher)) {
        Ok(running) => running,
        Err(failure) => return prepare_error::settle_bind(*failure, envelope.into_parts().1),
    };
    TurnAttempt {
        active: PreparedProcessWrite::new(running, prompt, access_mode),
        step: TurnStep::Send,
        committed: false,
    }
    .run(context, envelope)
    .await
}

pub(super) async fn handle_active<H: HarnessProcess, Auth>(
    mut active: Box<PreparedProcessWrite<H>>,
    context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    let asked = TurnStep::asked_by(
        &envelope.command,
        &context.owner,
        active.turn.dispatch.turn_id(),
    );
    if let Some(step) = asked
        && (step != TurnStep::Send || active.ready_for_write())
    {
        if matches!(step, TurnStep::Cancel(_)) {
            active.reject_steer(HostError::Intent);
        }
        let turn = TurnAttempt {
            active: *active,
            step,
            committed: false,
        };
        return super::boxed(|| turn.run(context, envelope)).await;
    }
    match &envelope.command {
        WorkerCommand::ResolvePermission {
            owner,
            request_id,
            decision,
        } if owner == &context.owner => {
            let request_id = request_id.clone();
            let decision = decision.clone();
            match active
                .turn
                .driver
                .resolve_permission(&request_id, decision)
                .await
            {
                Ok(()) => {
                    envelope.respond(Ok(WorkerReply::Unit));
                    FirstTurnWorkerState::Active(active)
                }
                Err(error) => {
                    envelope.respond(Err(match error {
                        DriverError::PermissionWithdrawn => HostError::PermissionWithdrawn,
                        _ => HostError::RecoveryRequired,
                    }));
                    FirstTurnWorkerState::Active(active)
                }
            }
        }
        WorkerCommand::DispatchCancel(intent)
            if intent.owner == context.owner
                && intent.turn_id == *active.turn.dispatch.turn_id() =>
        {
            match active.dispatch_cancel(intent).await {
                Ok(active) => {
                    envelope.respond(Ok(WorkerReply::Unit));
                    FirstTurnWorkerState::Active(Box::new(active))
                }
                Err(failure) => keep_active(*failure, envelope),
            }
        }
        WorkerCommand::Steer { .. } => {
            let deadline = envelope.deadline();
            let (command, responder) = envelope.into_parts();
            let WorkerCommand::Steer { intent, completion } = command else {
                unreachable!("Steer command matched")
            };
            super::turn_steer::dispatch(&mut active, intent, deadline, completion, responder);
            FirstTurnWorkerState::Active(active)
        }
        WorkerCommand::AcceptLatestCompleted => {
            super::boxed(|| super::turn_park::accept_latest_completed(*active, context, envelope))
                .await
        }
        WorkerCommand::WaitZero { .. } => {
            super::turn_park::wait_zero_active(active, context, envelope).await
        }
        WorkerCommand::ParkAfterZero { .. } => {
            super::turn_park::park_after_zero_active(*active, context, envelope)
        }
        WorkerCommand::BeginClose(command) if command.owner == context.owner => {
            active.reject_steer(HostError::Closed);
            closing::begin_active(
                ActiveCloseBeginState::new(*active, command.clone()),
                envelope.into_parts().1,
            )
            .await
        }
        _ => {
            envelope.reject(HostError::Intent);
            FirstTurnWorkerState::Active(active)
        }
    }
}
