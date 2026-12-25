use crate::HostError;

use super::super::{
    DriverError, HarnessProcess, PreparedProcessWrite, PreparedWriteError, WorkerEnvelope,
    WorkerReply,
};
use super::write_recovery::map_write;
use super::{FirstTurnWorkerContext, FirstTurnWorkerRecovery, FirstTurnWorkerState};

const HANDOFF_STDOUT_READS: usize = 4;

pub(super) async fn accept_terminal_once<H: HarnessProcess, Auth>(
    active: PreparedProcessWrite<H>,
    owner: sage_acp_protocol::scheduler::RuntimeOwner,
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
        Err(failure) => {
            envelope.respond(Err(map_write(&failure.error)));
            return FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::Terminal {
                failure,
                owner,
                cursor,
            }));
        }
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
                    Ok(false) => return terminal_recovery(failure, owner, cursor, envelope),
                    Err(error) => {
                        failure.error = PreparedWriteError::Driver(error);
                        return terminal_recovery(failure, owner, cursor, envelope);
                    }
                }
            }
            Err(failure) => return terminal_recovery(failure, owner, cursor, envelope),
        }
    }
}

type PreparedTurnWriteFailure<H> = Box<super::super::PreparedWriteFailure<PreparedProcessWrite<H>>>;

fn terminal_recovery<H: HarnessProcess>(
    failure: PreparedTurnWriteFailure<H>,
    owner: sage_acp_protocol::scheduler::RuntimeOwner,
    cursor: sage_acp_store::AdapterTurnCursor,
    envelope: WorkerEnvelope,
) -> FirstTurnWorkerState<H> {
    envelope.respond(Err(map_write(&failure.error)));
    FirstTurnWorkerState::Recovery(Box::new(FirstTurnWorkerRecovery::Terminal {
        failure,
        owner,
        cursor,
    }))
}
