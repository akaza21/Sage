use crate::{CoordinatorError, HostError};

use super::super::{
    DriverError, HarnessProcess, PreparedProcessWrite, PreparedWriteError, WorkerEnvelope,
    WorkerReply,
};
use super::turn_write::{TurnAttempt, TurnStep, map_write};
use super::{FirstTurnWorkerContext, FirstTurnWorkerState};

const HANDOFF_STDOUT_READS: usize = 4;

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
            let mut reads = 0;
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
                if reads < HANDOFF_STDOUT_READS && error == DriverError::NotReusable {
                    reads += 1;
                    match active.turn.driver.read_handoff_stdout(mailbox).await {
                        Ok(true) => continue,
                        Ok(false) => {}
                        Err(unread) => error = unread,
                    }
                }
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
