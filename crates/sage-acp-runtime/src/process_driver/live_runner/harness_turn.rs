use std::sync::Weak;

use crate::{
    AdapterPumpError, CoordinatorError, HostError, JournalError, PreparedProcessWrite,
    ProjectIntentAuthority, RuntimeHost, StartNotification,
};
use sage_acp_protocol::scheduler::SchedulerError;
use sage_acp_store::StoreError;

use super::{
    FirstTurnWorkerContext, FirstTurnWorkerRecovery, FirstTurnWorkerState, HarnessProcess,
    RunnerExit,
    configuration::{PendingConfig, settle_refusal},
    failed,
};
use crate::{
    PrepareRecovery,
    process_driver::{
        CompletedDriverParts, PrepareTurnError, PrepareTurnFailure, TurnStart,
        live_worker::{RetainedRecoveryGuard, boxed},
    },
};

pub(super) async fn open_started<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    mut state: FirstTurnWorkerState<H>,
    context: &FirstTurnWorkerContext<Auth>,
    host: &Weak<RuntimeHost>,
    pending_config: &mut Option<PendingConfig>,
    started: &mut Option<StartNotification>,
) -> Result<FirstTurnWorkerState<H>, RunnerExit<H>> {
    loop {
        state = match state {
            FirstTurnWorkerState::Reusable(parts) if parts.turn_started() => {
                let (next, notification) = open(parts, context, host, pending_config).await?;
                if notification.is_some() {
                    *started = notification;
                }
                next
            }
            FirstTurnWorkerState::Idle(parts) if parts.parts.turn_started() => {
                let (next, notification) = open_first(parts, context, host).await?;
                if notification.is_some() {
                    *started = notification;
                }
                next
            }
            state => return Ok(state),
        };
    }
}

async fn open<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    parts: Box<CompletedDriverParts<H>>,
    context: &FirstTurnWorkerContext<Auth>,
    host: &Weak<RuntimeHost>,
    pending_config: &mut Option<PendingConfig>,
) -> Result<(FirstTurnWorkerState<H>, Option<StartNotification>), RunnerExit<H>> {
    let now_millis = context.clock.now_millis();
    let turn = match boxed(|| {
        parts.prepare_and_bind(&context.coordinator, TurnStart::Harness { now_millis })
    })
    .await
    {
        Ok(turn) => turn,
        Err(failure) if refused(&failure) => {
            tracing::info!(
                activation_checkpoint = "live_runner.harness_turn.declined",
                error = %failure.error,
                detail = ?failure.error,
                "ACP live runner declined a harness-started Turn"
            );
            let mut parts = Box::new(failure.parts);
            match parts
                .completed
                .decline_started_turn(now_millis, &mut parts.transport)
                .await
            {
                Ok(()) => {}
                Err(AdapterPumpError::Refused(refusal))
                    if settle_refusal(pending_config, refusal) => {}
                Err(error) => {
                    tracing::warn!(
                        activation_checkpoint = "live_runner.harness_turn.decline",
                        ?error,
                        "ACP live runner could not decline a harness-started Turn"
                    );
                    return Err(failed(FirstTurnWorkerState::Reusable(parts)));
                }
            }
            return Ok((FirstTurnWorkerState::Reusable(parts), None));
        }
        Err(failure) => {
            tracing::warn!(
                activation_checkpoint = "live_runner.harness_turn.open",
                error = %failure.error,
                recovery_kind = failure.recovery.as_ref().map(PrepareRecovery::kind),
                "ACP live runner could not open a harness-started Turn"
            );
            return Err(failed(FirstTurnWorkerState::Recovery(
                FirstTurnWorkerRecovery::Halted(Box::new(RetainedRecoveryGuard::from_driver(
                    "harness-turn-next",
                    failure.parts,
                    failure.recovery,
                ))),
            )));
        }
    };
    activate(turn, context, host).await
}

async fn open_first<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    parts: Box<crate::process_driver::CompletedActivationDriverParts<H>>,
    context: &FirstTurnWorkerContext<Auth>,
    host: &Weak<RuntimeHost>,
) -> Result<(FirstTurnWorkerState<H>, Option<StartNotification>), RunnerExit<H>> {
    let start = TurnStart::Harness {
        now_millis: context.clock.now_millis(),
    };
    let prepared = match parts.prepare_first_turn(&context.coordinator, start).await {
        Ok(turn) => turn,
        Err(failure) => {
            if failure.recovery.is_none() {
                let mut parts = Box::new(failure.parts);
                if parts
                    .parts
                    .decline_started_turn(&mut parts.transport)
                    .is_err()
                {
                    let now_millis = context.clock.now_millis();
                    if let Err(error) = context
                        .coordinator
                        .notice_refused_harness_turn(&context.owner, now_millis)
                        .await
                    {
                        tracing::warn!(?error, "ACP live runner could not record a refused Turn");
                    }
                    return Err(failed(FirstTurnWorkerState::Idle(parts)));
                }
                if parts.accept_idle_stdout_chunk(&[]).is_err() {
                    return Err(failed(FirstTurnWorkerState::Idle(parts)));
                }
                return Ok((FirstTurnWorkerState::Idle(parts), None));
            }
            tracing::warn!(
                activation_checkpoint = "live_runner.harness_turn.open_first",
                error = %failure.error,
                recovery_kind = failure.recovery.as_ref().map(PrepareRecovery::kind),
                "ACP live runner could not open initial harness-started Turn"
            );
            return Err(failed(FirstTurnWorkerState::Recovery(
                FirstTurnWorkerRecovery::Halted(Box::new(RetainedRecoveryGuard::from_activation(
                    "harness-turn-first",
                    failure.parts,
                    failure.recovery,
                ))),
            )));
        }
    };
    let turn = match prepared.bind_harness_driver(
        context.journal.clone(),
        std::sync::Arc::clone(&context.publisher),
    ) {
        Ok(turn) => turn,
        Err(failure) => {
            tracing::warn!(
                activation_checkpoint = "live_runner.harness_turn.bind_first",
                error = %failure.error,
                "ACP live runner could not bind initial harness-started Turn"
            );
            return Err(failed(FirstTurnWorkerState::Recovery(
                FirstTurnWorkerRecovery::Halted(Box::new(failure.retained)),
            )));
        }
    };
    activate(turn, context, host).await
}

async fn activate<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    turn: crate::process_driver::PreparedDriverTurn<H>,
    context: &FirstTurnWorkerContext<Auth>,
    host: &Weak<RuntimeHost>,
) -> Result<(FirstTurnWorkerState<H>, Option<StartNotification>), RunnerExit<H>> {
    let turn_id = turn.dispatch.turn_id().clone();
    let mut active = Box::new(PreparedProcessWrite::started_by_harness(turn));
    let notification = match host
        .upgrade()
        .ok_or(HostError::Closed)
        .and_then(|host| host.try_notify_turn_started(context.owner.clone(), turn_id))
    {
        Ok(notification) => notification,
        Err(error) => {
            tracing::warn!(
                activation_checkpoint = "live_runner.harness_turn.notify",
                ?error,
                "ACP live runner could not report a harness-started Turn"
            );
            return Err(failed(FirstTurnWorkerState::Active(active)));
        }
    };
    if let Err(error) = active
        .turn
        .driver
        .adopt_started_turn(context.clock.now_millis())
        .await
    {
        tracing::warn!(
            activation_checkpoint = "live_runner.harness_turn.adopt",
            ?error,
            "ACP live runner could not read a harness-started Turn"
        );
        return Err(failed(FirstTurnWorkerState::Active(active)));
    }
    Ok((FirstTurnWorkerState::Active(active), Some(notification)))
}

fn refused<P>(failure: &PrepareTurnFailure<P>) -> bool {
    failure.recovery.is_none()
        && matches!(
            &failure.error,
            PrepareTurnError::Prepare(
                CoordinatorError::Intent
                    | CoordinatorError::Scheduler(SchedulerError::TurnCapacity)
                    | CoordinatorError::Journal(JournalError::Store(
                        StoreError::Capacity { .. }
                            | StoreError::RepositoryBusy(_)
                            | StoreError::Conflict("sessionEpoch")
                    ))
            )
        )
}

pub(super) fn settle(pending: &mut Option<StartNotification>) -> Result<(), HostError> {
    let Some(notification) = pending else {
        return Ok(());
    };
    match notification.settled() {
        Ok(true) => *pending = None,
        Ok(false) => {}
        Err(error) => {
            tracing::warn!(
                activation_checkpoint = "live_runner.harness_turn.started",
                ?error,
                "ACP live runner's host refused a harness-started Turn"
            );
            return Err(error);
        }
    }
    Ok(())
}
