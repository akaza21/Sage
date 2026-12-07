mod activation;
mod activation_parts;
mod close;
mod driver;
mod idle_close;
mod live_runner;
mod live_worker;
mod mailbox;
mod prepared_write;
mod reader;
mod reusable_close;
mod reuse;
mod runner_control;
mod session_config;
#[cfg(all(any(test, feature = "test-support"), feature = "fixture"))]
mod test_support;
mod types;
mod worker_command;
mod write_fence;

pub use close::ActiveCloseBeginState;
pub(crate) use close::{
    CloseError, CloseFailure, ClosingProcessWrite, WorkerZeroProof, ZeroCloseState,
};
pub(crate) use driver::DriverStep;
pub use driver::ProcessAdapterDriver;
pub(super) use idle_close::{
    IdleCloseBeginState, IdleCloseError, IdleCloseFailure, IdleClosingState, IdleZeroState,
};
pub use live_runner::{
    ActivationStartFailure, LiveRunnerExit, LiveRunnerHandle, RunnerStartSubstep,
};
pub use live_worker::FirstTurnWorkerContext;
pub(crate) use live_worker::{FirstTurnWorkerRecovery, FirstTurnWorkerState};
#[cfg(any(test, feature = "test-support"))]
pub(crate) use mailbox::PromptIntent;
pub(crate) use mailbox::ReaderTerminal;
pub(crate) use mailbox::{CancelIntent, ControlMessage};
pub use mailbox::{DriverMailbox, MailboxError};
pub use prepared_write::PreparedProcessWrite;
pub(crate) use prepared_write::{PreparedWriteError, PreparedWriteFailure};
pub(crate) use reader::ProcessExitWatcher;
pub use reader::{BlockingStdout, BlockingStdoutReader};
pub(super) use reusable_close::{ReusableCloseBeginState, ReusableClosingState, ReusableZeroState};
pub(super) use reuse::{
    CompletedDriverParts, PrepareDriverTurnError, PrepareDriverTurnFailure, RebindFailure,
};
pub(crate) use reuse::{PreparedDriverTurn, ZeroProcessHandoff};
pub use runner_control::{RunnerControl, RunnerProcessControl};
pub(crate) use types::{CoordinatorZeroToken, DriverProgress};
pub(crate) use types::{DispatchSource, FirstDeliveryUnknown, PendingExit, TeardownDetail};
pub use types::{
    DriverClock, DriverError, ProcessTreeControl, StdinTransport, SystemDriverClock, TeardownCause,
    TreeLeaseOwner,
};
pub use worker_command::ProcessLivePort;
pub(crate) use worker_command::{WorkerCommand, WorkerEnvelope, WorkerReply};
use write_fence::WriteFence;
pub(crate) use write_fence::WriteFenceError;

#[cfg(any(test, feature = "fixture"))]
pub fn protocol_failure_requests_tree_exit() -> bool {
    matches!(
        types::tree_exit(TeardownCause::ProtocolFailure),
        sage_acp_core::process::TreeExit::ProtocolFailure
    )
}

#[cfg(all(any(test, feature = "test-support"), feature = "fixture"))]
pub use test_support::cancel_dispatch_observation::{
    CancelDispatchObservation, observe_process_live_port_cancel_at_capacity,
};

#[cfg(test)]
mod activation_tests;
#[cfg(test)]
mod first_turn_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod worker_tests;
pub use activation::{ActivationDriverError, ActivationProcessDriver};
pub(crate) use activation_parts::{
    ActivationProjectionRecoveryHandoff, FirstTurnBindFailure, PrepareActivationTurnError,
    PrepareActivationTurnFailure, PreparedActivationTurn,
};
pub use activation_parts::{ActivationZeroProcessHandoff, CompletedActivationDriverParts};
