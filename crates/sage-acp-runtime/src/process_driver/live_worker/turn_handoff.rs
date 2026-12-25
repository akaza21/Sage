use crate::HostError;

use super::super::{
    DriverError, HarnessProcess, PreparedProcessWrite, PreparedWriteError, PreparedWriteFailure,
    WorkerEnvelope, WorkerReply,
};
use super::turn_write::{TurnAttempt, TurnStep, map_write};
use super::{FirstTurnWorkerContext, FirstTurnWorkerState};

const HANDOFF_STDOUT_READS: usize = 4;

pub(super) async fn accept_terminal_once<H: HarnessProcess, Auth>(
    active: PreparedProcessWrite<H>,
    cursor: sage_acp_store::AdapterTurnCursor,
    context: &FirstTurnWorkerContext<Auth>,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    let mut active = match active.accept_terminal(&cursor) {
        Ok(active) => active,
        Err(failure)
            if matches!(
                failure.error,
                PreparedWriteError::Intent
                    | PreparedWriteError::Coordinator(
                        crate::CoordinatorError::AdapterCursorForeign
                            | crate::CoordinatorError::AdapterCursorStale
                    )
            ) =>
        {
            envelope.respond(Err(HostError::Intent));
            return FirstTurnWorkerState::Active(Box::new(failure.state));
        }
        Err(failure) => return terminal_recovery(*failure, cursor, envelope),
    };
    active.settle_steer();
    let mut reads = 0;
    loop {
        match active.try_into_completed(context.mailbox.as_ref()) {
            Ok(completed) => {
                envelope.respond(Ok(WorkerReply::Unit));
                return FirstTurnWorkerState::Reusable(Box::new(completed));
            }
            Err(mut failure)
                if reads < HANDOFF_STDOUT_READS
                    && matches!(
                        failure.error,
                        PreparedWriteError::Driver(DriverError::NotReusable)
                    ) =>
            {
                reads += 1;
                match failure
                    .state
                    .turn
                    .driver
                    .read_handoff_stdout(context.mailbox.as_ref())
                    .await
                {
                    Ok(true) => active = failure.state,
                    Ok(false) => return terminal_recovery(*failure, cursor, envelope),
                    Err(error) => {
                        failure.error = PreparedWriteError::Driver(error);
                        return terminal_recovery(*failure, cursor, envelope);
                    }
                }
            }
            Err(failure) => return terminal_recovery(*failure, cursor, envelope),
        }
    }
}

fn terminal_recovery<H: HarnessProcess>(
    failure: PreparedWriteFailure<PreparedProcessWrite<H>>,
    cursor: sage_acp_store::AdapterTurnCursor,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    envelope.respond(Err(map_write(&failure.error)));
    TurnAttempt {
        active: failure.state,
        step: TurnStep::Terminal(cursor),
        committed: false,
    }
    .into_state()
}
