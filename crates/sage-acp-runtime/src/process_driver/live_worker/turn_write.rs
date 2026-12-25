use sage_acp_protocol::{contract::SageTurnId, scheduler::RuntimeOwner};
use sage_acp_store::{AdapterTurnCursor, SendObservation, StoreError};

use super::super::{
    DriverError, HarnessProcess, PreparedProcessWrite, PreparedWriteError, PreparedWriteFailure,
    WorkerCommand, WorkerEnvelope, WorkerReply,
};
use super::{FirstTurnWorkerContext, FirstTurnWorkerRecovery, FirstTurnWorkerState};
use crate::{CoordinatorError, HostCancelIntent, HostError, JournalError};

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
            active,
            step,
            committed,
        } = self;
        let now_millis = context.clock.now_millis();
        let sent = |(active, write)| (active, WorkerReply::Write(write));
        let done = |active| (active, WorkerReply::Unit);
        let result = match &step {
            TurnStep::Send if committed => active.retry_send_projection(now_millis).await.map(sent),
            TurnStep::Send => active.dispatch_once(now_millis).await.map(sent),
            TurnStep::Observe(observation) if committed => {
                active.retry_observation_projection(*observation).map(done)
            }
            TurnStep::Observe(observation) => {
                active.observe(*observation, now_millis).await.map(done)
            }
            TurnStep::Cancel(intent) => active.begin_cancel(intent).await.map(done),
            TurnStep::Terminal(cursor) => {
                return super::turn_handoff::accept_terminal_once(
                    active,
                    cursor.clone(),
                    context,
                    envelope,
                )
                .await;
            }
        };
        match result {
            Ok((active, reply)) => {
                envelope.respond(Ok(reply));
                FirstTurnWorkerState::Active(Box::new(active))
            }
            Err(failure) => settle_failure(*failure, step, committed, envelope),
        }
    }

    pub(super) fn into_state(self) -> FirstTurnWorkerState<H> {
        FirstTurnWorkerState::Recovery(FirstTurnWorkerRecovery::Turn(Box::new(self)))
    }
}

fn settle_failure<H: HarnessProcess>(
    failure: PreparedWriteFailure<PreparedProcessWrite<H>>,
    step: TurnStep,
    committed: bool,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    let committed = committed || failure.state.projection_retry_pending();
    let repeatable = match step {
        TurnStep::Send | TurnStep::Observe(_) => {
            committed || definitely_uncommitted(&failure.error)
        }
        TurnStep::Cancel(_) | TurnStep::Terminal(_) => !durable_commit_unknown(&failure.error),
    };
    if !repeatable {
        return keep_active(failure, envelope);
    }
    envelope.respond(Err(map_write(&failure.error)));
    TurnAttempt {
        active: failure.state,
        step,
        committed,
    }
    .into_state()
}

pub(super) fn keep_active<H: HarnessProcess>(
    failure: PreparedWriteFailure<PreparedProcessWrite<H>>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    envelope.respond(Err(map_write(&failure.error)));
    let active = if durable_commit_unknown(&failure.error) {
        failure.state.mark_durable_mutation_unknown()
    } else {
        failure.state
    };
    FirstTurnWorkerState::Active(Box::new(active))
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

fn durable_commit_unknown(error: &PreparedWriteError) -> bool {
    matches!(
        error,
        PreparedWriteError::Coordinator(CoordinatorError::Journal(JournalError::Store(
            StoreError::CommitUnknown
        )))
    )
}
