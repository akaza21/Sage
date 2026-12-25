use crate::{
    ConfigCompletionSink, DriverClock, DriverError, HostError, NativeRpcCompletionSink,
    NonfatalRefusal, ProjectIntentAuthority,
};
use sage_acp_core::{NativeRpcReply, NativeRpcRequest};

use super::super::{WorkerCommand, WorkerReply};
use super::{
    DriverStep, FirstTurnWorkerContext, FirstTurnWorkerState, HarnessProcess, RunnerStep,
    WorkerEnvelope, failed, requested_shutdown, terminal_cursor,
};

pub(super) struct PendingConfig {
    completion: PendingCompletion,
    deadline: std::time::Instant,
}

enum PendingCompletion {
    Config(ConfigCompletionSink),
    NativeRpc(NativeRpcCompletionSink),
}

impl PendingCompletion {
    fn complete(self, result: Result<(), HostError>) {
        match self {
            Self::Config(completion) => completion.complete(result),
            Self::NativeRpc(completion) => {
                completion.complete(result.and(Err(HostError::RecoveryRequired)))
            }
        }
    }
}

impl PendingConfig {
    pub(super) fn is_native_rpc(&self) -> bool {
        matches!(self.completion, PendingCompletion::NativeRpc(_))
    }

    pub(super) fn deadline_millis(&self, clock: &dyn DriverClock) -> i64 {
        let remaining = self
            .deadline
            .saturating_duration_since(std::time::Instant::now());
        let remaining_millis = i64::try_from(remaining.as_millis()).unwrap_or(i64::MAX);
        clock.now_millis().saturating_add(remaining_millis)
    }
}

pub(super) fn pending_deadline_millis(
    pending: &Option<PendingConfig>,
    clock: &dyn DriverClock,
) -> Option<i64> {
    pending.as_ref().map(|config| config.deadline_millis(clock))
}

pub(super) fn fail_pending_config(pending: &mut Option<PendingConfig>, error: HostError) {
    if let Some(config) = pending.take() {
        config.completion.complete(Err(error));
    }
}

pub(super) fn settle_refusal(
    pending: &mut Option<PendingConfig>,
    refusal: NonfatalRefusal,
) -> bool {
    let error = match refusal {
        NonfatalRefusal::ConfigMutation => HostError::ConfigMutationRejected,
        NonfatalRefusal::GoalMutation => HostError::GoalMutationRejected,
        NonfatalRefusal::SignIn => return true,
    };
    let Some(config) = pending.take() else {
        return false;
    };
    config.completion.complete(Err(error));
    true
}

pub(super) fn settle_pending_config(
    pending: &mut Option<PendingConfig>,
    config_pending: bool,
    native_rpc_pending: bool,
    native_reply: Option<NativeRpcReply>,
) -> bool {
    let Some(PendingConfig {
        completion,
        deadline,
    }) = pending.take()
    else {
        return false;
    };
    let waiting = match &completion {
        PendingCompletion::Config(_) => config_pending,
        PendingCompletion::NativeRpc(_) => native_rpc_pending,
    };
    match (completion, native_reply) {
        (PendingCompletion::NativeRpc(completion), Some(reply)) => completion.complete(Ok(reply)),
        (completion, _) if !waiting => completion.complete(Ok(())),
        (completion, _) if std::time::Instant::now() >= deadline => {
            completion.complete(Err(HostError::Deadline));
            return true;
        }
        (completion, _) => {
            *pending = Some(PendingConfig {
                completion,
                deadline,
            });
        }
    }
    false
}

pub(super) async fn handle_worker<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    mut state: FirstTurnWorkerState<H>,
    context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
    pending_config: &mut Option<PendingConfig>,
) -> RunnerStep<H> {
    let preempts_title = match &envelope.command {
        WorkerCommand::NativeRpc { intent, .. }
            if matches!(intent.request, NativeRpcRequest::RefreshCommands) =>
        {
            let result = if intent.owner == context.owner {
                state
                    .request_command_refresh()
                    .map(|()| NativeRpcReply::Controlled(None))
            } else {
                Err(HostError::Intent)
            };
            let (command, responder) = envelope.into_parts();
            responder.respond(result.clone().map(|_| WorkerReply::Unit));
            if let WorkerCommand::NativeRpc { completion, .. } = command {
                completion.complete(result);
            }
            return Ok((state, None));
        }
        WorkerCommand::AcceptTerminal { .. }
        | WorkerCommand::AcceptLatestCompleted
        | WorkerCommand::ObserveSend { .. }
        | WorkerCommand::AbandonConfiguration { .. } => false,
        WorkerCommand::NativeRpc { intent, .. } => !intent.passive(),
        _ => true,
    };
    if preempts_title && state.poll_idle_title(true).is_err() {
        envelope.reject(HostError::RecoveryRequired);
        return Err(failed(state));
    }
    match &envelope.command {
        WorkerCommand::Shutdown => {
            fail_pending_config(pending_config, HostError::Closed);
            state.save_and_stop_unfinished_turn().await;
            return Err(requested_shutdown(state, envelope));
        }
        WorkerCommand::AbandonConfiguration { owner } if owner != &context.owner => {
            envelope.reject(HostError::Intent);
            return Ok((state, None));
        }
        WorkerCommand::AbandonConfiguration { .. } => {
            state.abandon_passive_read();
            if pending_config.is_some() {
                fail_pending_config(pending_config, HostError::Closed);
                envelope.respond(Ok(WorkerReply::Unit));
            } else {
                envelope.reject(HostError::State);
            }
            return Ok((state, None));
        }
        WorkerCommand::BeginClose(_) | WorkerCommand::BeginPark => {
            fail_pending_config(pending_config, HostError::Closed);
        }
        WorkerCommand::ConfigureSession { .. } | WorkerCommand::NativeRpc { .. } => {
            begin_operation(&mut state, context, envelope, pending_config);
            return Ok((state, None));
        }
        _ => {}
    }
    let mut terminal_callback = terminal_cursor(&envelope);
    state = state.handle(context, envelope).await;
    loop {
        let FirstTurnWorkerState::Active(active) = &mut state else {
            return Ok((state, terminal_callback));
        };
        if !active.stdout_allowed() {
            return Ok((state, terminal_callback));
        }
        match active
            .turn
            .driver
            .resume_after_worker_control(context.mailbox.as_ref())
            .await
        {
            Ok(DriverStep::Progress(..)) => return Ok((state, terminal_callback)),
            Ok(DriverStep::YieldWorker { envelope, .. }) => {
                if matches!(&envelope.command, WorkerCommand::Shutdown) {
                    state.save_and_stop_unfinished_turn().await;
                    return Err(requested_shutdown(state, envelope));
                }
                if let Some(cursor) = terminal_cursor(&envelope)
                    && terminal_callback.replace(cursor).is_some()
                {
                    return Err(failed(state));
                }
                state = state.handle(context, envelope).await;
            }
            Err(DriverError::Refused(refusal)) if settle_refusal(pending_config, refusal) => {
                return Ok((state, terminal_callback));
            }
            Err(_) => return Err(failed(state)),
        }
    }
}

fn begin_operation<H: HarnessProcess, Auth>(
    state: &mut FirstTurnWorkerState<H>,
    context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
    pending_config: &mut Option<PendingConfig>,
) {
    let deadline = envelope.deadline();
    let (command, responder) = envelope.into_parts();
    let idle = if pending_config.is_some() {
        Err(HostError::State)
    } else {
        Ok(())
    };
    let (begun, completion) = match command {
        WorkerCommand::ConfigureSession { intent, completion } => (
            idle.and_then(|()| state.begin_configure(context, &intent, deadline)),
            PendingCompletion::Config(completion),
        ),
        WorkerCommand::NativeRpc { intent, completion } => (
            idle.and_then(|()| state.begin_native_rpc(context, &intent, deadline)),
            PendingCompletion::NativeRpc(completion),
        ),
        _ => unreachable!("mutation command matched"),
    };
    responder.respond(begun.clone().map(|()| WorkerReply::Unit));
    match begun {
        Ok(()) => {
            *pending_config = Some(PendingConfig {
                completion,
                deadline,
            });
        }
        Err(error) => completion.complete(Err(error)),
    }
}
