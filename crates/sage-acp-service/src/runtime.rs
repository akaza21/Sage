mod activation_pump;
mod adapter_pump;
mod adapter_store_journal;
mod bounded_thread;
mod coordinator;
#[cfg(test)]
pub mod host_browse;
mod journal;
mod journal_support;
pub use crate::core::later_permission;
#[cfg(all(test, feature = "fixture"))]
mod live_capacity;
mod live_engine;
#[cfg(any(test, feature = "test-support"))]
mod mailbox;
#[cfg(test)]
mod normalizer;
pub mod notice_routes;
mod notifier;

pub use activation_pump::{
    ActivatedSession, ActivationFlush, ActivationIntent, ActivationJournal, ActivationMode,
    ActivationPump, ActivationPumpError, ActivationStartupStep, ActivationTransport,
    CoordinatorActivationHandoff, CoordinatorActivationJournal, CoordinatorShutdownHandoff,
    IdleActivationParts, RecoveryActivationParts, TeardownActivationParts, intersect_capabilities,
};
#[cfg(any(test, feature = "test-support"))]
pub use activation_pump::{ActivationJournalError, ActivationReceipt};
pub use adapter_pump::PumpIntent;
#[cfg(all(test, feature = "fixture"))]
pub(crate) use adapter_pump::normalized_payload_bytes;
#[cfg(test)]
pub(crate) use adapter_pump::steer::steered_prompt_item;
pub(crate) use adapter_pump::{
    ActiveTurnIntent, AdapterBatchJournal, AdapterPump, AdapterPumpError, CompletedPumpParts,
    EgressTransport, FlushDisposition, NonfatalRefusal, PumpJournalError, QueueDisposition,
    SessionPumpIntent,
};
#[cfg(test)]
pub(crate) use adapter_pump::{DurableAdapterEvent, JournalReceipt, TurnScope};
pub use adapter_store_journal::SqliteAdapterBatchJournal;
pub use bounded_thread::{BoundedThread, ThreadWaitError};
mod process_driver;
#[cfg(all(test, feature = "fixture"))]
pub(crate) use process_driver::{
    CancelDispatchObservation, observe_process_live_port_cancel_at_capacity,
    protocol_failure_requests_tree_exit,
};
mod projection_publisher;
pub mod prompt_diagnostics;
mod runtime_host;
mod session_coordinator;
pub mod shared_host;
pub use sage_acp_core::terminal_detail;

pub use coordinator::{
    ActiveDispatch, CoordinatorError, PrepareDispatch, PrepareFailure, PrepareRecovery,
    ProjectIntentAuthority, SendCoordinator,
};
#[cfg(test)]
pub(crate) use journal::JournalRunner;
pub use journal::{JournalError, JournalHandle, JournalLane};
#[cfg(all(test, feature = "fixture"))]
pub(crate) use live_capacity::{
    CapacityScope, LiveCapacityError, LiveCapacityLease, LiveCapacityPool,
};
pub use live_engine::{LiveRuntimeEngine, LiveRuntimePort, LiveWrite};
#[cfg(any(test, feature = "test-support"))]
pub use mailbox::{MailboxError, ProjectionMailbox, PublishDisposition};
#[cfg(all(test, feature = "fixture"))]
pub(crate) use normalizer::{NormalizerInput, normalize};
pub use notifier::{
    NotificationError, NotificationRecovery, NotificationSink, NotificationSinkFuture,
    ProjectionNotifier, PublishError, PublishOutcome,
};
#[cfg(test)]
pub(crate) use process_driver::CompletedActivationDriverParts;
#[cfg(all(test, feature = "fixture"))]
pub(crate) use process_driver::MailboxError as DriverMailboxError;
#[cfg(all(test, windows, feature = "fixture"))]
pub(crate) use process_driver::{
    ActivationDriverError, ActiveCloseBeginState, BlockingStdoutReader,
};
pub(crate) use process_driver::{
    ActivationProcessDriver, ActivationProjectionRecoveryHandoff, ActivationStartFailure,
    ActivationZeroProcessHandoff, BlockingStdout, DriverClock, DriverError, DriverMailbox,
    FirstTurnWorkerContext, LiveRunnerExit, LiveRunnerHandle, PreparedProcessWrite,
    PreparedWriteError, ProcessLivePort, ProcessTreeControl, ReaderTerminal, RunnerControl,
    RunnerProcessControl, RunnerStartSubstep, StdinTransport, SystemDriverClock, TeardownCause,
};
#[cfg(all(test, feature = "fixture"))]
pub(crate) use process_driver::{ProcessAdapterDriver, TreeLeaseOwner};
#[cfg(test)]
pub(crate) use projection_publisher::ProjectionPublishError;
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
#[cfg(test)]
mod tests;
