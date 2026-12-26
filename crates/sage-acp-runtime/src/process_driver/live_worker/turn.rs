use std::sync::Arc;

use crate::{HostError, HostPromptIntent, ProjectIntentAuthority};
use sage_acp_core::HarnessAdapter;

use super::super::{
    CompletedActivationDriverParts, CompletedDriverParts, DriverError, HarnessProcess,
    PreparedActivationTurn, PreparedProcessWrite, TurnStart, WorkerCommand, WorkerEnvelope,
    WorkerReply,
};
use super::turn_write::{TurnAttempt, TurnStep, keep_active};
use super::{
    FirstTurnWorkerContext, FirstTurnWorkerState,
    closing::{self, EndingSession},
};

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
                .prepare_and_bind(
                    &context.coordinator,
                    TurnStart::Message(Box::new(intent.command)),
                )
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
        WorkerCommand::BeginClose(command) if command.owner == context.owner => {
            closing::begin(EndingSession::Reusable(parts), Some(command), responder).await
        }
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
                .prepare_first_turn(
                    &context.coordinator,
                    TurnStart::Message(Box::new(intent.command)),
                )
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
        WorkerCommand::BeginClose(command) if command.owner == context.owner => {
            closing::begin(EndingSession::Idle(parts, None), Some(command), responder).await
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
            let command = command.clone();
            let session = EndingSession::Idle(Box::new(turn.parts), Some(Box::new(turn.dispatch)));
            return closing::begin(session, Some(command), envelope.into_parts().1).await;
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
            let driver = &mut active.turn.driver;
            let resolved = driver.resolve_permission(&request_id, decision).await;
            envelope.respond(match resolved {
                Ok(()) => Ok(WorkerReply::Unit),
                Err(DriverError::PermissionWithdrawn) => Err(HostError::PermissionWithdrawn),
                Err(_) => Err(HostError::RecoveryRequired),
            });
            FirstTurnWorkerState::Active(active)
        }
        WorkerCommand::DispatchCancel(intent)
            if intent.owner == context.owner
                && intent.turn_id == *active.turn.dispatch.turn_id() =>
        {
            match active.dispatch_cancel(intent).await {
                Ok(()) => envelope.respond(Ok(WorkerReply::Unit)),
                Err(error) => keep_active(&mut active, &error, envelope),
            }
            FirstTurnWorkerState::Active(active)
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
            if active.turn.driver.take_durable_mutation_unknown() {
                active.mark_durable_mutation_unknown();
            }
            let command = command.clone();
            let responder = envelope.into_parts().1;
            closing::begin(EndingSession::Active(active), Some(command), responder).await
        }
        _ => {
            envelope.reject(HostError::Intent);
            FirstTurnWorkerState::Active(active)
        }
    }
}
