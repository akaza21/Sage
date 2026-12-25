use std::{any::Any, sync::Arc, time::Instant};

use crate::{
    ActivationProcessDriver, BlockingStdout, HostError, ProjectIntentAuthority,
    RunnerProcessControl,
};
use sage_acp_core::TreeExit;

use super::{
    ActivationDriverError, BlockingStdoutReader, ControlMessage, DriverMailbox, DriverStep,
    FirstTurnWorkerContext, FirstTurnWorkerRecovery, FirstTurnWorkerState, HarnessProcess,
    ProcessExitWatcher, WorkerEnvelope,
};
use crate::BoundedThread;

mod activation;
mod classification;
mod configuration;
mod drive;
mod handle;
mod harness_turn;
mod observability;
mod process_exit;
mod shutdown;
mod terminal;

use drive::drive;

use handle::RunInput;
pub use handle::{ActivationStartFailure, LiveRunnerExit, LiveRunnerHandle, RunnerStartSubstep};
use shutdown::{cleanup_budget, finish};
use terminal::{acknowledge as acknowledge_terminal, cursor as terminal_cursor};

type RetainedRunnerRecovery = Box<dyn Any + Send>;

struct RunOutcome {
    exit: LiveRunnerExit,
    recovery: Option<RetainedRunnerRecovery>,
}

impl RunOutcome {
    fn failed(recovery: impl Any + Send) -> Self {
        Self {
            exit: LiveRunnerExit::Failed,
            recovery: Some(Box::new(recovery)),
        }
    }
}

enum RunnerAction<H: HarnessProcess> {
    Continue(FirstTurnWorkerState<H>),
    Failure(FirstTurnWorkerState<H>),
    Shutdown(Box<FirstTurnWorkerState<H>>, WorkerEnvelope),
}

pub(super) struct RunnerExit<H: HarnessProcess> {
    state: FirstTurnWorkerState<H>,
    shutdown: Option<WorkerEnvelope>,
    pub(super) reason: TreeExit,
}

fn run<
    H: HarnessProcess<Tree: RunnerProcessControl>,
    Auth: ProjectIntentAuthority + 'static,
    Out: BlockingStdout + Send + 'static,
>(
    activation: ActivationProcessDriver<H>,
    input: RunInput<H, Auth, Out>,
) -> RunOutcome {
    let control = activation.clone_control();
    let RunInput {
        context,
        stdout,
        host,
        mailbox,
        ready,
        cleanup_deadline,
    } = input;
    let reader_mailbox = Arc::clone(&mailbox);
    let mut reader = match BoundedThread::spawn("sage-acp-stdout", move || {
        BlockingStdoutReader::new(stdout).run(reader_mailbox.as_ref());
    }) {
        Ok(reader) => reader,
        Err(_) => {
            let failure = recover_activation_startup(
                activation,
                RunnerStartSubstep::StdoutReader,
                mailbox.as_ref(),
                None,
                None,
                cleanup_deadline,
            );
            return match ready.send(Err(failure)) {
                Ok(()) => RunOutcome {
                    exit: LiveRunnerExit::Failed,
                    recovery: None,
                },
                Err(error) => RunOutcome::failed(error.0),
            };
        }
    };
    let watcher_mailbox = Arc::clone(&mailbox);
    let watcher_control = control.clone();
    let mut watcher = match BoundedThread::spawn("sage-acp-process-exit", move || {
        ProcessExitWatcher::new(watcher_control).run(watcher_mailbox.as_ref());
    }) {
        Ok(watcher) => watcher,
        Err(_) => {
            let failure = recover_activation_startup(
                activation,
                RunnerStartSubstep::ProcessExitWatcher,
                mailbox.as_ref(),
                Some(&mut reader),
                None,
                cleanup_deadline,
            );
            return match ready.send(Err(failure)) {
                Ok(()) => RunOutcome {
                    exit: LiveRunnerExit::Failed,
                    recovery: None,
                },
                Err(error) => RunOutcome::failed(error.0),
            };
        }
    };
    let mut initial =
        match sage_core::rt::block_on(activation::complete(activation, mailbox.as_ref())) {
            Ok(initial) => initial,
            Err(failure) => {
                let failure = recover_activation_startup(
                    failure.driver,
                    failure.substep,
                    mailbox.as_ref(),
                    Some(&mut reader),
                    Some(&mut watcher),
                    cleanup_deadline,
                );
                return match ready.send(Err(failure)) {
                    Ok(()) => RunOutcome {
                        exit: LiveRunnerExit::Failed,
                        recovery: None,
                    },
                    Err(error) => RunOutcome::failed(error.0),
                };
            }
        };
    if let FirstTurnWorkerState::Idle(parts) = &mut initial {
        parts.parts.hydrate_model_config(&mut parts.transport);
        parts.parts.hydrate_goal(&mut parts.transport);
    }
    if ready.send(Ok(())).is_err() {
        let (recovery, _) = finish(
            failed(initial),
            mailbox.as_ref(),
            &control,
            &mut reader,
            &mut watcher,
            cleanup_deadline,
            &context,
        );
        return RunOutcome {
            exit: LiveRunnerExit::Failed,
            recovery,
        };
    }
    let exit = sage_core::rt::block_on(drive(initial, &context, host));
    let (recovery, recovered_after_exit) = finish(
        exit,
        mailbox.as_ref(),
        &control,
        &mut reader,
        &mut watcher,
        cleanup_deadline,
        &context,
    );
    RunOutcome {
        exit: if recovery.is_some() || recovered_after_exit {
            LiveRunnerExit::Failed
        } else {
            LiveRunnerExit::Shutdown
        },
        recovery,
    }
}

fn recover_activation_startup<H: HarnessProcess<Tree: RunnerProcessControl>>(
    driver: ActivationProcessDriver<H>,
    substep: RunnerStartSubstep,
    mailbox: &DriverMailbox,
    reader: Option<&mut BoundedThread>,
    watcher: Option<&mut BoundedThread>,
    deadline: Instant,
) -> handle::ActivationStartFailure<H> {
    mailbox.close();
    let failure = match driver.take_projection_recovery_before(deadline) {
        Ok(handoff) => handle::ActivationStartFailure::Projection { handoff, substep },
        Err(failure) => {
            let error = failure.error;
            let mut driver = failure.driver;
            driver.fail_before_runner();
            if matches!(error, ActivationDriverError::Tree) {
                tracing::warn!(
                    activation_checkpoint = "live_runner.startup.recover",
                    projection_error = ?error,
                    ?substep,
                    "ACP startup recovery retained driver after projection convergence timeout"
                );
                handle::ActivationStartFailure::Retained { driver, substep }
            } else {
                match driver.take_zero_process_handoff_before(deadline) {
                    Ok(handoff) => handle::ActivationStartFailure::Teardown { handoff, substep },
                    Err(teardown_failure) => {
                        tracing::warn!(
                            activation_checkpoint = "live_runner.startup.recover",
                            projection_error = ?error,
                            teardown_error = ?teardown_failure.error,
                            ?substep,
                            "ACP startup recovery retained driver after teardown wait failed"
                        );
                        handle::ActivationStartFailure::Retained {
                            driver: teardown_failure.driver,
                            substep,
                        }
                    }
                }
            }
        }
    };
    if let Some(reader) = reader {
        let _ = reader.wait(deadline.saturating_duration_since(Instant::now()));
    }
    if let Some(watcher) = watcher {
        let _ = watcher.wait(deadline.saturating_duration_since(Instant::now()));
    }
    failure
}

fn closing<H: HarnessProcess>(state: &FirstTurnWorkerState<H>) -> bool {
    match state {
        FirstTurnWorkerState::Closing(_)
        | FirstTurnWorkerState::Closed
        | FirstTurnWorkerState::Recovery(FirstTurnWorkerRecovery::Closing(_)) => true,
        FirstTurnWorkerState::Recovery(_) => false,
        other => other.has_durable_completed_cursor() || other.has_durable_cancelled_cursor(),
    }
}

fn process_tail(message: &ControlMessage) -> bool {
    matches!(
        message,
        ControlMessage::StdoutChunk(_)
            | ControlMessage::ReaderTerminal(_)
            | ControlMessage::ProcessExit(_)
    )
}

fn failed<H: HarnessProcess>(state: FirstTurnWorkerState<H>) -> RunnerExit<H> {
    let reason = match &state {
        FirstTurnWorkerState::Active(active) => active
            .turn
            .driver
            .teardown_exit()
            .unwrap_or(TreeExit::ProtocolFailure),
        _ => TreeExit::ProtocolFailure,
    };
    RunnerExit {
        state,
        shutdown: None,
        reason,
    }
}

fn failed_with_exit<H: HarnessProcess>(
    state: FirstTurnWorkerState<H>,
    reason: TreeExit,
    pending_config: &mut Option<configuration::PendingConfig>,
) -> RunnerExit<H> {
    configuration::fail_pending_config(pending_config, HostError::RecoveryRequired);
    RunnerExit {
        state,
        shutdown: None,
        reason,
    }
}

pub(super) fn requested_shutdown<H: HarnessProcess>(
    state: FirstTurnWorkerState<H>,
    envelope: WorkerEnvelope,
) -> RunnerExit<H> {
    let reason = if matches!(state, FirstTurnWorkerState::Closed)
        || state.has_durable_completed_cursor()
        || state.has_durable_cancelled_cursor()
    {
        TreeExit::Cancelled
    } else {
        TreeExit::ParentShutdown
    };
    RunnerExit {
        state,
        shutdown: Some(envelope),
        reason,
    }
}
