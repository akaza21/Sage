//! Atomic fork-and-rebind conversation rewind across continuation session chains.

use sage_acp_protocol::{
    contract::{ProjectionRevision, SageAgentSessionId, SageTurnId},
    intent::ExternalId,
    scheduler::RuntimeOwner,
};
use sage_db::database::Database;

use super::UndoneThread;
use crate::store::StoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkRewindCommand {
    pub owner: RuntimeOwner,
    pub turn_id: SageTurnId,
    pub rewind_turns: Vec<SageTurnId>,
    /// Newly forked truncated external session ID, or `None` for a clean `T0` restart.
    pub new_external_session_id: Option<ExternalId>,
    pub now_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedForkRewind {
    pub new_session_id: SageAgentSessionId,
    pub thread: UndoneThread,
    pub published: Option<ProjectionRevision>,
}

pub fn record_fork_rewind(
    _database: &Database,
    _command: &ForkRewindCommand,
) -> Result<RecordedForkRewind, StoreError> {
    Err(StoreError::Conflict("forkRewindUnimplemented"))
}
