use sage_acp_core::{ActiveTurnIntent, HarnessTurnAuthority};
use sage_acp_protocol::scheduler::SchedulerError;
use sage_acp_store::{PrepareTurnCommand, StoreError};

use super::DriverError;
use crate::{
    ActiveDispatch, CoordinatorError, JournalError, PrepareDispatch, PrepareRecovery,
    ProjectIntentAuthority, SendCoordinator, SessionTreeLease,
};

pub(crate) enum TurnStart {
    Message(Box<PrepareTurnCommand>),
    Harness { now_millis: i64 },
}

#[derive(Debug, thiserror::Error)]
pub enum PrepareTurnError {
    #[error("the reusable driver no longer owns its live session tree")]
    MissingLease,
    #[error("durable Turn preparation failed")]
    Prepare(CoordinatorError),
    #[error("a duplicate Turn intent requires authoritative recovery")]
    Duplicate,
    #[error("the store-minted Turn identity is invalid")]
    Identity,
    #[error("the quiescent driver could not bind the prepared Turn")]
    Rebind(DriverError),
}

pub struct PrepareTurnFailure<P> {
    pub parts: P,
    pub recovery: Option<PrepareRecovery>,
    pub error: PrepareTurnError,
}

impl<P> PrepareTurnFailure<P> {
    pub(super) fn nothing_recorded(&self) -> bool {
        self.recovery.is_none()
            && matches!(
                &self.error,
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
}

pub(super) async fn prepare<Auth: ProjectIntentAuthority>(
    lease: &SessionTreeLease,
    coordinator: &SendCoordinator<Auth>,
    authority: Option<HarnessTurnAuthority>,
    start: TurnStart,
) -> Result<(ActiveDispatch, ActiveTurnIntent), (Option<PrepareRecovery>, PrepareTurnError)> {
    let prepared = match start {
        TurnStart::Message(command) => lease.prepare_turn(coordinator, *command).await,
        TurnStart::Harness { now_millis } => lease
            .open_harness_turn(coordinator, authority, now_millis)
            .await
            .map(|dispatch| PrepareDispatch::Applied(Box::new(dispatch))),
    };
    let dispatch = match prepared {
        Ok(PrepareDispatch::Applied(dispatch)) => dispatch,
        Ok(PrepareDispatch::Duplicate) => return Err((None, PrepareTurnError::Duplicate)),
        Err(failure) => return Err((failure.recovery, PrepareTurnError::Prepare(failure.error))),
    };
    match ActiveTurnIntent::store_minted(dispatch.turn_id().clone()) {
        Ok(active_turn) => Ok((*dispatch, active_turn)),
        Err(_) => Err((
            Some(PrepareRecovery::Committed(dispatch)),
            PrepareTurnError::Identity,
        )),
    }
}
