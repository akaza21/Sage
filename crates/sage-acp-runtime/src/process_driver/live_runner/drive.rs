use crate::process_driver::mailbox::ReceiveMode;
use sage_acp_core::HarnessAdapter;
use std::sync::Weak;

use crate::adapter_pump::session_config::{hydrate_model_config, offer};
use crate::{AdapterPumpError, HostError, ProjectIntentAuthority, ReaderTerminal, RuntimeHost};
use sage_acp_core::TreeExit;

use super::{
    ControlMessage, FirstTurnWorkerContext, FirstTurnWorkerState, HarnessProcess, RunnerExit,
    RunnerStep, acknowledge_terminal,
    classification::log_unexpected_mailbox,
    closing,
    configuration::{
        PendingConfig, fail_pending_config, handle_worker, pending_deadline_millis,
        settle_pending_config, settle_refusal,
    },
    failed, process_tail, terminal,
};

mod active;

pub(super) async fn drive<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    state: FirstTurnWorkerState<H>,
    context: &FirstTurnWorkerContext<Auth>,
    host: Weak<RuntimeHost>,
) -> RunnerExit<H> {
    let mut pending_config = None;
    let Err(exit) = run_until_exit(state, context, host, &mut pending_config).await;
    let error = if exit.shutdown.is_some() {
        HostError::Closed
    } else {
        HostError::RecoveryRequired
    };
    fail_pending_config(&mut pending_config, error);
    exit
}

async fn run_until_exit<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    mut state: FirstTurnWorkerState<H>,
    context: &FirstTurnWorkerContext<Auth>,
    host: Weak<RuntimeHost>,
    pending_config: &mut Option<PendingConfig>,
) -> Result<std::convert::Infallible, RunnerExit<H>> {
    let mut notified = None;
    let mut pending = None;
    let mut started = None;
    let mut eof_deadline_millis = None;
    loop {
        let title_tick = match state.poll_idle_title(false) {
            Ok(pending) => pending.then(|| context.clock.now_millis().saturating_add(100)),
            Err(_) => return Err(failed(state)),
        };

        match &mut state {
            FirstTurnWorkerState::Reusable(parts) => {
                let completed = &mut parts.completed;
                hydrate_model_config(&mut completed.adapter, &mut parts.transport);
                if completed.idle_decoder.is_frame_aligned() {
                    offer(
                        &mut completed.adapter,
                        &mut parts.transport,
                        HarnessAdapter::deferred_fork_release,
                    );
                }
            }
            FirstTurnWorkerState::Idle(parts) => {
                offer(
                    &mut parts.parts.adapter,
                    &mut parts.transport,
                    HarnessAdapter::discover_commands,
                );
            }
            FirstTurnWorkerState::Active(active) => active.settle_steer(),
            _ => {}
        }
        state =
            super::harness_turn::open_started(state, context, &host, pending_config, &mut started)
                .await?;
        if super::harness_turn::settle(&mut started).is_err() {
            return Err(failed(state));
        }
        let native_reply = if pending_config
            .as_ref()
            .is_some_and(PendingConfig::is_native_rpc)
        {
            state.take_native_rpc_reply()
        } else {
            None
        };
        if settle_pending_config(
            pending_config,
            state.config_pending(),
            state.native_rpc_pending(),
            native_reply,
        ) {
            state.abandon_passive_read();
        }
        if let Err(error) = terminal::queue(&state, &host, &notified, &mut pending) {
            tracing::warn!(
                activation_checkpoint = "live_runner.drive.terminal_notification",
                ?error,
                "ACP live runner failed before receiving a worker command"
            );
            return Err(failed(state));
        }
        let eof = &mut eof_deadline_millis;
        let (next, terminal_callback) = match state {
            FirstTurnWorkerState::Active(active) => {
                active::step(active, context, pending_config, eof).await?
            }
            waiting => step(waiting, context, pending_config, eof, title_tick).await?,
        };
        if terminal_callback.is_some_and(|cursor| {
            acknowledge_terminal(&cursor, &mut pending, &mut notified).is_err()
        }) {
            return Err(failed(next));
        }
        state = next;
    }
}

async fn step<H: HarnessProcess, Auth: ProjectIntentAuthority>(
    mut state: FirstTurnWorkerState<H>,
    context: &FirstTurnWorkerContext<Auth>,
    pending_config: &mut Option<PendingConfig>,
    eof_deadline_millis: &mut Option<i64>,
    title_tick: Option<i64>,
) -> RunnerStep<H> {
    let (idle, checkpoint) = match state {
        FirstTurnWorkerState::Idle(_) => (true, "live_runner.drive.idle"),
        FirstTurnWorkerState::Reusable(_) => (true, "live_runner.drive.reusable"),
        _ => (false, "live_runner.drive.retained"),
    };
    let clock = context.clock.as_ref();
    let idle_deadlines = [*eof_deadline_millis, title_tick].map(|at| at.filter(|_| idle));
    let deadline = wait_deadline(pending_config, idle_deadlines, clock);
    match context
        .mailbox
        .wait_until(ReceiveMode::All, deadline, clock)
    {
        Ok(Some(ControlMessage::Worker(envelope))) => {
            return handle_worker(state, context, envelope, pending_config).await;
        }
        Ok(Some(ControlMessage::StdoutChunk(chunk)))
            if idle || matches!(state, FirstTurnWorkerState::Prepared { .. }) =>
        {
            let accepted = match &mut state {
                FirstTurnWorkerState::Idle(parts) => parts.accept_idle_stdout_chunk(&chunk),
                FirstTurnWorkerState::Prepared { turn, .. } => {
                    turn.parts.accept_idle_stdout_chunk(&chunk)
                }
                FirstTurnWorkerState::Reusable(parts) => {
                    let transport = &mut parts.transport;
                    parts
                        .completed
                        .accept_idle_stdout_chunk(&chunk, clock.now_millis(), transport)
                        .await
                }
                _ => unreachable!("idle output matched"),
            };
            match accepted {
                Ok(()) => {}
                Err(AdapterPumpError::Refused(refusal))
                    if settle_refusal(pending_config, refusal) => {}
                Err(error) => {
                    tracing::warn!(
                        activation_checkpoint = checkpoint,
                        ?error,
                        "ACP idle stdout frame rejected between turns"
                    );
                    return Err(failed(state));
                }
            }
        }
        Ok(Some(ControlMessage::ProcessExit(reason))) if idle => {
            return Err(RunnerExit {
                state,
                shutdown: None,
                reason,
            });
        }
        Ok(Some(ControlMessage::ReaderTerminal(ReaderTerminal::Eof))) if idle => {
            *eof_deadline_millis = Some(reader_eof_deadline(clock));
            fail_pending_config(pending_config, HostError::RecoveryRequired);
        }
        Ok(Some(message)) if !idle && closing(&state) && process_tail(&message) => {}
        Ok(None) if pending_config.is_some() || (idle && title_tick.is_some()) => {}
        Ok(None) if idle && eof_deadline_millis.is_some() => {
            return Err(RunnerExit {
                state,
                shutdown: None,
                reason: TreeExit::Exited { code: None },
            });
        }
        result => {
            log_unexpected_mailbox(checkpoint, &result);
            return Err(failed(state));
        }
    }
    Ok((state, None))
}

fn reader_eof_deadline(clock: &dyn crate::DriverClock) -> i64 {
    i64::try_from(sage_core::limits::LIMITS.deadlines_ms.tree_termination)
        .map_or(i64::MAX, |budget| clock.now_millis().saturating_add(budget))
}

pub(super) fn wait_deadline(
    pending_config: &Option<PendingConfig>,
    deadlines: impl IntoIterator<Item = Option<i64>>,
    clock: &dyn crate::DriverClock,
) -> Option<i64> {
    std::iter::once(pending_deadline_millis(pending_config, clock))
        .chain(deadlines)
        .flatten()
        .min()
}

#[cfg(test)]
#[path = "drive_tests.rs"]
mod tests;
