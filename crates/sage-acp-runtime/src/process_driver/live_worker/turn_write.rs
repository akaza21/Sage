use std::time::{Duration, Instant};

use sage_acp_protocol::{contract::SageTurnId, scheduler::RuntimeOwner};
use sage_acp_store::{AdapterTurnCursor, SendObservation};

use super::super::live_runner::commit_unknown;
use super::super::{
    DriverError, HarnessProcess, PreparedProcessWrite, PreparedWriteError, WorkerCommand,
    WorkerEnvelope, WorkerReply,
};
use super::{FirstTurnWorkerContext, FirstTurnWorkerRecovery, FirstTurnWorkerState};
use crate::{CoordinatorError, HostCancelIntent, HostError, JournalError};

const HANDOFF_PATIENCE: Duration = Duration::from_secs(5);

/// A step of the running turn that can be asked for again when it is cut off.
#[derive(PartialEq)]
pub(crate) enum TurnStep {
    Send,
    Observe(SendObservation),
    Cancel(HostCancelIntent),
    Terminal(AdapterTurnCursor),
}

impl TurnStep {
    pub(super) fn asked_by(
        command: &WorkerCommand,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
    ) -> Option<Self> {
        let (asked_owner, asked_turn, step) = match command {
            WorkerCommand::DispatchPrompt { owner, turn_id } => (owner, turn_id, Self::Send),
            WorkerCommand::ObserveSend {
                owner,
                turn_id,
                observation,
            } => (owner, turn_id, Self::Observe(*observation)),
            WorkerCommand::BeginCancel(intent) => {
                (&intent.owner, &intent.turn_id, Self::Cancel(intent.clone()))
            }
            WorkerCommand::AcceptTerminal { owner, cursor } => {
                (owner, cursor.turn_id(), Self::Terminal(cursor.clone()))
            }
            _ => return None,
        };
        (asked_owner == owner && asked_turn == turn_id).then_some(step)
    }
}

/// One try at a step of the running turn. `committed` says that an earlier try
/// stored the step and only showing it is left to do.
pub(crate) struct TurnAttempt<H: HarnessProcess> {
    pub(super) active: PreparedProcessWrite<H>,
    pub(super) step: TurnStep,
    pub(super) committed: bool,
}

impl<H: HarnessProcess> TurnAttempt<H> {
    pub(super) async fn handle<Auth>(
        self,
        context: &FirstTurnWorkerContext<Auth>,
        envelope: WorkerEnvelope,
    ) -> FirstTurnWorkerState<H> {
        let turn_id = self.active.turn.dispatch.turn_id();
        if TurnStep::asked_by(&envelope.command, &context.owner, turn_id).as_ref()
            != Some(&self.step)
        {
            envelope.reject(HostError::RecoveryRequired);
            return self.into_state();
        }
        self.run(context, envelope).await
    }

    pub(super) async fn run<Auth>(
        self,
        context: &FirstTurnWorkerContext<Auth>,
        envelope: WorkerEnvelope,
    ) -> FirstTurnWorkerState<H> {
        let Self {
            mut active,
            step,
            committed,
        } = self;
        let now_millis = context.clock.now_millis();
        let unit = |()| WorkerReply::Unit;
        let result = match &step {
            TurnStep::Send if committed => active
                .retry_send_projection(now_millis)
                .await
                .map(WorkerReply::Write),
            TurnStep::Send => active
                .dispatch_once(now_millis)
                .await
                .map(WorkerReply::Write),
            TurnStep::Observe(observation) if committed => {
                active.retry_observation_projection(*observation).map(unit)
            }
            TurnStep::Observe(observation) => {
                active.observe(*observation, now_millis).await.map(unit)
            }
            TurnStep::Cancel(intent) => active.begin_cancel(intent).await.map(unit),
            TurnStep::Terminal(cursor) => {
                let cursor = cursor.clone();
                return accept_terminal_once(active, cursor, context, envelope).await;
            }
        };
        let error = match result {
            Ok(reply) => {
                envelope.respond(Ok(reply));
                return FirstTurnWorkerState::Active(Box::new(active));
            }
            Err(error) => error,
        };
        let committed = committed || active.projection_retry_pending();
        let repeatable = match step {
            TurnStep::Send | TurnStep::Observe(_) => committed || definitely_uncommitted(&error),
            TurnStep::Cancel(_) | TurnStep::Terminal(_) => !commit_unknown(&error),
        };
        if !repeatable {
            keep_active(&mut active, &error, envelope);
            return FirstTurnWorkerState::Active(Box::new(active));
        }
        envelope.respond(Err(map_write(&error)));
        Self {
            active,
            step,
            committed,
        }
        .into_state()
    }

    pub(super) fn into_state(self) -> FirstTurnWorkerState<H> {
        FirstTurnWorkerState::Recovery(FirstTurnWorkerRecovery::Turn(Box::new(self)))
    }
}

pub(super) async fn accept_terminal_once<H: HarnessProcess, Auth>(
    mut active: PreparedProcessWrite<H>,
    cursor: sage_acp_store::AdapterTurnCursor,
    context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    let mailbox = context.mailbox.as_ref();
    let error = match active.accept_terminal(&cursor) {
        Ok(()) => {
            active.settle_steer();
            let give_up_at = Instant::now() + HANDOFF_PATIENCE;
            loop {
                let mut error = match active.try_into_completed(mailbox) {
                    Ok(completed) => {
                        envelope.respond(Ok(WorkerReply::Unit));
                        return FirstTurnWorkerState::Reusable(Box::new(completed));
                    }
                    Err(failure) => {
                        let error;
                        (active, error) = *failure;
                        error
                    }
                };
                let patience = give_up_at.saturating_duration_since(Instant::now());
                if !patience.is_zero() && error == DriverError::NotReusable {
                    let driver = &mut active.turn.driver;
                    match driver.read_handoff_stdout(mailbox, patience).await {
                        Ok(true) => continue,
                        Ok(false) => {}
                        Err(unread) => error = unread,
                    }
                }
                tracing::warn!(?error, "ACP worker could not hand over a finished Turn");
                break PreparedWriteError::Driver(error);
            }
        }
        Err(
            PreparedWriteError::Intent
            | PreparedWriteError::Coordinator(
                CoordinatorError::AdapterCursorForeign | CoordinatorError::AdapterCursorStale,
            ),
        ) => {
            envelope.respond(Err(HostError::Intent));
            return FirstTurnWorkerState::Active(Box::new(active));
        }
        Err(error) => error,
    };
    envelope.respond(Err(map_write(&error)));
    TurnAttempt {
        active,
        step: TurnStep::Terminal(cursor),
        committed: false,
    }
    .into_state()
}

pub(super) fn keep_active<H: HarnessProcess>(
    active: &mut PreparedProcessWrite<H>,
    error: &PreparedWriteError,
    envelope: WorkerEnvelope,
) {
    envelope.respond(Err(map_write(error)));
    if commit_unknown(error) {
        active.mark_durable_mutation_unknown();
    }
}

pub(super) fn map_write(error: &PreparedWriteError) -> HostError {
    match error {
        PreparedWriteError::Intent | PreparedWriteError::Fence(_) => HostError::Intent,
        PreparedWriteError::Driver(DriverError::Refused(crate::NonfatalRefusal::SignIn)) => {
            HostError::SignInRequired
        }
        PreparedWriteError::Coordinator(_) | PreparedWriteError::Driver(_) => {
            HostError::RecoveryRequired
        }
    }
}

fn definitely_uncommitted(error: &PreparedWriteError) -> bool {
    matches!(
        error,
        PreparedWriteError::Coordinator(CoordinatorError::Journal(
            JournalError::Capacity { .. } | JournalError::Deadline
        ))
    )
}
