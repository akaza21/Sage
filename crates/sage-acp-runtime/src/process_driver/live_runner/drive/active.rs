use crate::process_driver::mailbox::ReceiveMode;
use crate::{
    DriverClock, DriverError, HostError, PreparedProcessWrite, ProjectIntentAuthority,
    ReaderTerminal, TeardownCause,
    process_driver::{WorkerEnvelope, live_worker::boxed},
};

use super::super::{
    ControlMessage, DriverMailbox, DriverStep, FirstTurnWorkerContext, FirstTurnWorkerState,
    HarnessProcess, RunnerStep,
    classification::{control_kind, log_unexpected_mailbox},
    configuration::{PendingConfig, handle_worker, settle_refusal},
    failed, process_exit, process_tail,
};
use super::wait_deadline;

enum Next {
    Continue,
    Worker(Box<WorkerEnvelope>),
    Reconcile,
    Fail,
    Lost,
}

pub(super) async fn step<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    mut active: Box<PreparedProcessWrite<H>>,
    context: &FirstTurnWorkerContext<Auth>,
    pending_config: &mut Option<PendingConfig>,
    eof_deadline_millis: &mut Option<i64>,
) -> RunnerStep<H> {
    let next = next_step(&mut active, context, pending_config, eof_deadline_millis).await;
    if matches!(next, Next::Reconcile) {
        boxed(|| process_exit::reconcile(&mut active, context)).await;
    }
    let state = FirstTurnWorkerState::Active(active);
    match next {
        Next::Worker(envelope) => handle_worker(state, context, *envelope, pending_config).await,
        Next::Lost => {
            drop(pending_config.take());
            Err(failed(state))
        }
        Next::Fail | Next::Reconcile => Err(failed(state)),
        Next::Continue => Ok((state, None)),
    }
}

async fn next_step<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    active: &mut PreparedProcessWrite<H>,
    context: &FirstTurnWorkerContext<Auth>,
    pending_config: &mut Option<PendingConfig>,
    eof_deadline_millis: &mut Option<i64>,
) -> Next {
    let started = std::time::Instant::now();
    let clock = context.clock.as_ref();
    let mailbox = context.mailbox.as_ref();
    let title_tick = active.turn.driver.title_poll_deadline_millis();
    if title_tick.is_some() && active.turn.driver.poll_title().is_err() {
        return Next::Fail;
    }
    if active.stdout_allowed() {
        let deadline = turn_deadline(active, pending_config, *eof_deadline_millis, None, clock);
        return match active
            .turn
            .driver
            .run_next_step_until(mailbox, deadline)
            .await
        {
            Ok(DriverStep::Progress(..)) => Next::Continue,
            Ok(DriverStep::YieldWorker { envelope, .. }) => Next::Worker(Box::new(envelope)),
            Err(DriverError::Refused(refusal)) if settle_refusal(pending_config, refusal) => {
                Next::Continue
            }
            Err(DriverError::Refused(_)) => Next::Fail,
            Err(DriverError::TeardownRequired(TeardownCause::ProcessExit)) => Next::Reconcile,
            Err(DriverError::Tree) if active.turn.driver.terminal_outcome().is_some() => {
                Next::Reconcile
            }
            Err(_) if active.has_durable_terminal() => {
                let deadline =
                    turn_deadline(active, pending_config, *eof_deadline_millis, None, clock);
                match mailbox.wait_until(ReceiveMode::Control, deadline, clock) {
                    Ok(Some(ControlMessage::Worker(envelope))) => Next::Worker(Box::new(envelope)),
                    Ok(Some(message)) if process_tail(&message) => Next::Continue,
                    Ok(None) if pending_config.is_some() || active.steer_pending() => {
                        Next::Continue
                    }
                    _ => Next::Lost,
                }
            }
            Err(error) => {
                tracing::warn!(
                    activation_checkpoint = "live_runner.drive.active_stdout",
                    ?error,
                    "ACP live runner failed while awaiting stdout"
                );
                Next::Fail
            }
        };
    }
    let title_tick = active.turn.driver.title_poll_deadline_millis();
    let deadline = turn_deadline(
        active,
        pending_config,
        *eof_deadline_millis,
        title_tick,
        clock,
    );
    let mode = if active.awaiting_write_observation() {
        ReceiveMode::WriteObservation
    } else {
        ReceiveMode::All
    };
    match mailbox.wait_until(mode, deadline, clock) {
        Ok(Some(ControlMessage::Worker(envelope))) => Next::Worker(Box::new(envelope)),
        Ok(Some(message)) if active.has_durable_terminal() && process_tail(&message) => {
            Next::Continue
        }
        Ok(None) => match settle_due_exit(active, mailbox, clock).await {
            Some(Ok(())) => Next::Lost,
            Some(Err(error)) => after_exit(active, Err(error)),
            None if pending_config.is_some()
                || eof_deadline_millis.is_some()
                || active.steer_pending()
                || title_tick.is_some() =>
            {
                Next::Continue
            }
            None => Next::Lost,
        },
        Ok(Some(ControlMessage::ReaderTerminal(ReaderTerminal::Eof))) => {
            let now_millis = clock.now_millis();
            let observed = active.turn.driver.observe_reader_eof(now_millis).await;
            if observed.is_ok() {
                *eof_deadline_millis = active.turn.driver.pending_exit_deadline_millis();
            }
            after_exit(active, observed)
        }
        Ok(Some(ControlMessage::ProcessExit(exit))) => {
            let now_millis = clock.now_millis();
            let driver = &mut active.turn.driver;
            let observed = driver.observe_process_exit(exit, now_millis).await;
            after_exit(active, observed)
        }
        result => {
            log_unexpected_mailbox("live_runner.drive.active_control", &result);
            crate::prompt_diagnostics::failed(
                "runner.awaiting_write_observation",
                started,
                &HostError::RecoveryRequired,
                (
                    "message",
                    result
                        .as_ref()
                        .ok()
                        .and_then(|message| message.as_ref())
                        .map(control_kind),
                    "stdout_allowed",
                    active.stdout_allowed(),
                    "ready_for_write",
                    active.ready_for_write(),
                    "terminal",
                    active.turn.driver.terminal_outcome(),
                ),
            );
            Next::Fail
        }
    }
}

fn after_exit<H: HarnessProcess>(
    active: &PreparedProcessWrite<H>,
    observed: Result<(), DriverError>,
) -> Next {
    match observed {
        Ok(()) => Next::Continue,
        Err(DriverError::TeardownRequired(TeardownCause::ProcessExit) | DriverError::Tree)
            if active.turn.driver.terminal_outcome().is_some() =>
        {
            Next::Reconcile
        }
        Err(_) => Next::Lost,
    }
}

fn turn_deadline<H: HarnessProcess>(
    active: &PreparedProcessWrite<H>,
    pending_config: &Option<PendingConfig>,
    eof_deadline_millis: Option<i64>,
    title_tick: Option<i64>,
    clock: &dyn DriverClock,
) -> Option<i64> {
    let deadlines = [
        eof_deadline_millis,
        active.turn.driver.pending_exit_deadline_millis(),
        active.pending_steer_deadline_millis(clock),
        title_tick,
    ];
    wait_deadline(pending_config, deadlines, clock)
}

async fn settle_due_exit<H: HarnessProcess>(
    active: &mut PreparedProcessWrite<H>,
    mailbox: &DriverMailbox,
    clock: &dyn DriverClock,
) -> Option<Result<(), DriverError>> {
    let deadline = active.turn.driver.pending_exit_deadline_millis()?;
    if clock.now_millis() < deadline {
        return None;
    }
    Some(
        active
            .turn
            .driver
            .run_next_step_until(mailbox, Some(deadline))
            .await
            .map(|_| ()),
    )
}
