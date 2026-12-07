mod activation_pump;
mod adapter_pump;
mod adapter_store_journal;
mod bounded_thread;
pub mod chat_title;
mod coordinator;
#[cfg(test)]
mod host_browse;
mod journal;
mod journal_support;
mod live_engine;
#[cfg(any(test, feature = "test-support", feature = "fixture"))]
mod mailbox;
mod notice_routes;
mod notifier;
mod process_driver;
mod projection_publisher;
mod prompt_diagnostics;
pub mod repository_mutation_guard;
mod runtime_host;
mod session_coordinator;
pub mod shared_host;
#[cfg(any(test, feature = "fixture", feature = "test-support"))]
mod test_support;
pub mod turn_workspace;

pub use activation_pump::{
    ActivatedSession, ActivationFlush, ActivationIntent, ActivationJournal, ActivationMode,
    ActivationPump, ActivationTransport, CoordinatorActivationHandoff,
    CoordinatorActivationJournal, CoordinatorShutdownHandoff, IdleActivationParts,
    intersect_capabilities,
};
#[cfg(any(test, feature = "test-support", feature = "fixture"))]
pub use activation_pump::{ActivationJournalError, ActivationReceipt};
pub(crate) use activation_pump::{
    ActivationPumpError, ActivationStartupStep, RecoveryActivationParts, TeardownActivationParts,
};
#[cfg(test)]
pub(crate) use adapter_pump::JournalReceipt;
pub use adapter_pump::PumpIntent;
#[cfg(any(test, feature = "fixture"))]
pub use adapter_pump::normalized_payload_bytes;
pub use adapter_pump::steer::steered_prompt_item;
pub use adapter_pump::{
    ActiveTurnIntent, AdapterBatchJournal, AdapterPump, AdapterPumpError, DurableAdapterEvent,
    EgressTransport, SessionPumpIntent, TurnScope,
};
pub(crate) use adapter_pump::{
    CompletedPumpParts, FlushDisposition, NonfatalRefusal, PumpJournalError, QueueDisposition,
};
pub use adapter_store_journal::SqliteAdapterBatchJournal;
pub use bounded_thread::{BoundedThread, ThreadWaitError};
pub use coordinator::{
    ActiveDispatch, CoordinatorError, PrepareDispatch, ProjectIntentAuthority, SendCoordinator,
};
pub(crate) use coordinator::{PrepareFailure, PrepareRecovery};
#[cfg(any(test, feature = "test-support", feature = "fixture"))]
pub use journal::JournalRunner;
pub use journal::{JournalError, JournalHandle, JournalLane};
pub use live_engine::{LiveRuntimeEngine, LiveRuntimePort, LiveWrite};
#[cfg(any(test, feature = "test-support", feature = "fixture"))]
pub use mailbox::{MailboxError, ProjectionMailbox, PublishDisposition};
pub use notice_routes::{ProjectionNoticeRoutes, route_projection_notice};
pub use notifier::{
    NotificationError, NotificationSink, NotificationSinkFuture, ProjectionNotifier, PublishOutcome,
};
pub(crate) use notifier::{NotificationRecovery, PublishError};
#[cfg(any(test, feature = "fixture"))]
pub use process_driver::protocol_failure_requests_tree_exit;
pub use process_driver::{
    ActivationDriverError, ActivationProcessDriver, ActivationStartFailure,
    ActivationZeroProcessHandoff, ActiveCloseBeginState, BlockingStdout, BlockingStdoutReader,
    CompletedActivationDriverParts, DriverClock, DriverError, DriverMailbox,
    FirstTurnWorkerContext, LiveRunnerExit, LiveRunnerHandle, MailboxError as DriverMailboxError,
    PreparedProcessWrite, ProcessAdapterDriver, ProcessLivePort, ProcessTreeControl, RunnerControl,
    RunnerProcessControl, RunnerStartSubstep, StdinTransport, SystemDriverClock, TeardownCause,
    TreeLeaseOwner,
};
pub(crate) use process_driver::{
    ActivationProjectionRecoveryHandoff, PreparedWriteError, ReaderTerminal,
};
#[cfg(all(any(test, feature = "test-support"), feature = "fixture"))]
pub use process_driver::{CancelDispatchObservation, observe_process_live_port_cancel_at_capacity};
#[cfg(any(test, feature = "test-support", feature = "fixture"))]
pub use projection_publisher::ProjectionPublishError;
pub use projection_publisher::{ProjectionPublishStatus, ProjectionPublisher, TurnNotice};
pub use prompt_diagnostics::failed as log_prompt_failed;
pub use runtime_host::HostState;
pub use runtime_host::{
    ConfigCompletionSink, HostCancelIntent, HostCloseIntent, HostError, HostOutcome,
    HostPromptIntent, HostSteerIntent, IdleParkClaim, NativeRpcCompletionSink, PromptWrite,
    RuntimeEngine, RuntimeHost, RuntimeShutdownRecovery, SteerCompletionSink,
};
pub(crate) use runtime_host::{StartNotification, TerminalNotification};
pub use session_coordinator::{
    ActivationRecovery, SessionCoordinator, SessionCoordinatorError, SessionTreeLease,
    ZeroProcessProof,
};
#[cfg(any(test, feature = "fixture"))]
pub use test_support::live_capacity::{
    CapacityScope, LiveCapacityError, LiveCapacityLease, LiveCapacityPool,
};
#[cfg(any(test, feature = "fixture"))]
pub use test_support::normalizer::{NormalizerInput, normalize};
#[cfg(any(test, feature = "test-support"))]
pub use test_support::stub_engine::{StubEngine, StubRuntimeEngine};

#[cfg(test)]
mod journal_admission_tests;
#[cfg(test)]
mod notifier_tests;
#[cfg(all(test, feature = "fixture"))]
pub(crate) use sage_acp_store::store_fixtures;
#[cfg(test)]
mod tests;
