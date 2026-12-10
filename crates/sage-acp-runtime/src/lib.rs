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
pub mod output_spill;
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

pub(crate) use activation_pump::ActivationStartupStep;
pub use activation_pump::{
    ActivatedSession, ActivationFlush, ActivationIntent, ActivationJournal, ActivationPump,
    ActivationPumpError, ActivationTransport, CoordinatorActivationHandoff,
    CoordinatorActivationJournal, CoordinatorShutdownHandoff, IdleActivationParts,
    RecoveryActivationParts, TeardownActivationParts, intersect_capabilities,
};
#[cfg(any(test, feature = "test-support", feature = "fixture"))]
pub use activation_pump::{ActivationJournalError, ActivationReceipt};
#[cfg(any(test, feature = "fixture"))]
pub use adapter_pump::normalized_payload_bytes;
pub use adapter_pump::steer::steered_prompt_item;
pub use adapter_pump::{
    AdapterBatchJournal, AdapterPump, AdapterPumpError, CompletedPumpParts, DurableActivityItem,
    DurableAdapterEvent, FlushDisposition, JournalReceipt, JournalRejectReason, NonfatalRefusal,
    PumpJournalError, QueueDisposition, SessionPumpIntent, SessionScope, TeardownReason, TurnScope,
};
pub use adapter_store_journal::SqliteAdapterBatchJournal;
pub use bounded_thread::{BoundedThread, ThreadWaitError};
pub use coordinator::{
    ActiveDispatch, AmbiguousTurnReservation, CoordinatorError, PrepareDispatch, PrepareFailure,
    PrepareRecovery, ProjectIntentAuthority, SendCoordinator,
};
#[cfg(any(test, feature = "test-support", feature = "fixture"))]
pub use journal::JournalRunner;
pub use journal::{JournalBatchBuilder, JournalError, JournalHandle, JournalLane, JournalTicket};
pub use live_engine::{LiveRuntimeEngine, LiveRuntimePort, LiveWrite};
#[cfg(any(test, feature = "test-support", feature = "fixture"))]
pub use mailbox::{MailboxError, ProjectionMailbox, PublishDisposition};
pub use notice_routes::{ProjectionNoticeRoutes, route_projection_notice};
pub use notifier::{
    NotificationError, NotificationRecovery, NotificationSink, NotificationSinkFuture,
    ProjectionNotifier, PublishError, PublishOutcome,
};
pub use output_spill::{
    DEFAULT_SLICE_BYTES, MAX_SLICE_BYTES, MAX_SPILL_BLOB_BYTES, MAX_SPILL_GLOBAL_BYTES,
    MAX_SPILL_SESSION_BYTES, MAX_SPILL_SLOTS, MIN_SLICE_BYTES, OutputSpillStore, SpillLimits,
    SpillReadError, is_hex64,
};
pub(crate) use process_driver::ReaderTerminal;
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
    ProcessAdapterDriver, ProcessLivePort, ProcessTreeControl, RunnerControl, RunnerProcessControl,
    RunnerStartSubstep, StdinTransport, SystemDriverClock, TeardownCause, TreeLeaseOwner,
    WorkerZeroProof, WriteFenceError, ZeroCloseState, ZeroProcessHandoff,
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
    HostPromptIntent, HostSteerIntent, IdleParkClaim, NativeRpcCompletionSink,
    OperationCompletionSink, PromptWrite, RuntimeEngine, RuntimeHost, RuntimeShutdownRecovery,
    SteerCompletionSink,
};
pub(crate) use runtime_host::{StartNotification, TerminalNotification};
pub use session_coordinator::{
    ActivationFailure, ActivationRecovery, SessionCoordinator, SessionCoordinatorError,
    SessionTreeLease, ZeroProcessProof,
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
