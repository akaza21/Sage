#![warn(unreachable_pub)]

mod activation_pump;
mod adapter_pump;
mod adapter_store_journal;
mod bounded_thread;
pub mod chat_title;
mod coordinator;
#[cfg(test)]
pub mod host_browse;
mod journal;
mod journal_support;
#[cfg(any(test, feature = "fixture"))]
mod live_capacity;
mod live_engine;
#[cfg(any(test, feature = "test-support", feature = "fixture"))]
mod mailbox;
#[cfg(any(test, feature = "fixture"))]
mod normalizer;
pub mod notice_routes;
mod notifier;
mod process_driver;
mod projection_publisher;
pub mod prompt_diagnostics;
pub mod repository_mutation_guard;
mod runtime_host;
mod session_coordinator;
pub mod shared_host;
pub mod turn_workspace;

pub use activation_pump::{
    ActivatedSession, ActivationFlush, ActivationIntent, ActivationJournal, ActivationMode,
    ActivationPump, ActivationPumpError, ActivationStartupStep, ActivationTransport,
    CoordinatorActivationHandoff, CoordinatorActivationJournal, CoordinatorShutdownHandoff,
    IdleActivationParts, RecoveryActivationParts, TeardownActivationParts, intersect_capabilities,
};
#[cfg(any(test, feature = "test-support", feature = "fixture"))]
pub use activation_pump::{ActivationJournalError, ActivationReceipt};
pub use adapter_pump::PumpIntent;
#[cfg(any(test, feature = "fixture"))]
pub use adapter_pump::normalized_payload_bytes;
pub use adapter_pump::steer::steered_prompt_item;
pub use adapter_pump::{
    ActiveTurnIntent, AdapterBatchJournal, AdapterPump, AdapterPumpError, CompletedPumpParts,
    DurableAdapterEvent, EgressTransport, FlushDisposition, JournalReceipt, NonfatalRefusal,
    PumpJournalError, QueueDisposition, SessionPumpIntent, TurnScope,
};
pub use adapter_store_journal::SqliteAdapterBatchJournal;
pub use bounded_thread::{BoundedThread, ThreadWaitError};
pub use coordinator::{
    ActiveDispatch, CoordinatorError, PrepareDispatch, PrepareFailure, PrepareRecovery,
    ProjectIntentAuthority, SendCoordinator,
};
#[cfg(any(test, feature = "test-support", feature = "fixture"))]
pub use journal::JournalRunner;
pub use journal::{JournalError, JournalHandle, JournalLane};
#[cfg(any(test, feature = "fixture"))]
pub use live_capacity::{CapacityScope, LiveCapacityError, LiveCapacityLease, LiveCapacityPool};
pub use live_engine::{LiveRuntimeEngine, LiveRuntimePort, LiveWrite};
#[cfg(any(test, feature = "test-support", feature = "fixture"))]
pub use mailbox::{MailboxError, ProjectionMailbox, PublishDisposition};
#[cfg(any(test, feature = "fixture"))]
pub use normalizer::{NormalizerInput, normalize};
pub use notifier::{
    NotificationError, NotificationRecovery, NotificationSink, NotificationSinkFuture,
    ProjectionNotifier, PublishError, PublishOutcome,
};
#[cfg(any(test, feature = "fixture"))]
pub use process_driver::protocol_failure_requests_tree_exit;
pub use process_driver::{
    ActivationDriverError, ActivationProcessDriver, ActivationProjectionRecoveryHandoff,
    ActivationRebindFailure, ActivationStartFailure, ActivationZeroProcessHandoff,
    ActiveCloseBeginState, BlockingStdout, BlockingStdoutReader, CloseError, CloseFailure,
    ClosingProcessWrite, CompletedActivationDriverParts, CoordinatorZeroToken, DriverClock,
    DriverError, DriverMailbox, DriverProgress, FirstTurnBindError, FirstTurnBindFailure,
    FirstTurnWorkerContext, LiveRunnerExit, LiveRunnerHandle, MailboxError as DriverMailboxError,
    PrepareActivationTurnError, PrepareActivationTurnFailure, PreparedActivationTurn,
    PreparedDriverTurn, PreparedProcessWrite, PreparedWriteError, PreparedWriteFailure,
    ProcessAdapterDriver, ProcessLivePort, ProcessTreeControl, ReaderTerminal, RunnerControl,
    RunnerProcessControl, RunnerStartSubstep, StdinTransport, SystemDriverClock, TeardownCause,
    TreeLeaseOwner, WorkerZeroProof, WriteFenceError, ZeroCloseState, ZeroProcessHandoff,
};
#[cfg(all(any(test, feature = "test-support"), feature = "fixture"))]
pub use process_driver::{CancelDispatchObservation, observe_process_live_port_cancel_at_capacity};
#[cfg(any(test, feature = "test-support", feature = "fixture"))]
pub use projection_publisher::ProjectionPublishError;
pub use projection_publisher::{ProjectionPublishStatus, ProjectionPublisher, TurnNotice};
pub use runtime_host::HostState;
pub use runtime_host::{
    ConfigCompletionSink, HostCancelIntent, HostCloseIntent, HostError, HostOutcome,
    HostPromptIntent, HostSteerIntent, IdleParkClaim, NativeRpcCompletionSink, PromptWrite,
    RuntimeEngine, RuntimeHost, RuntimeShutdownRecovery, StartNotification, SteerCompletionSink,
    TerminalNotification,
};
pub use session_coordinator::{
    ActivationRecovery, SessionCoordinator, SessionCoordinatorError, SessionTreeLease,
    ZeroProcessProof,
};

#[cfg(test)]
mod journal_admission_tests;
#[cfg(test)]
mod notifier_tests;
#[cfg(all(test, feature = "fixture"))]
mod store_fixtures;
#[cfg(test)]
mod tests;
