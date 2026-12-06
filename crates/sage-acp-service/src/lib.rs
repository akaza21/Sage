#![warn(unreachable_pub)]

pub mod attached_context;
pub mod attached_context_artifact;
pub mod attached_context_render;
pub mod bindings;
pub mod chat_queue;
pub mod delegation;
#[cfg(any(test, feature = "fixture"))]
pub mod fixture;
pub mod ipc;
pub mod prompt_mentions;
pub mod prompt_send;
pub mod runtime {
    pub use sage_acp_runtime::HostCancelIntent;
    #[cfg(all(test, feature = "fixture"))]
    pub(crate) use sage_acp_runtime::{
        ActivatedSession, ActivationFlush, ActivationIntent, ActivationJournal,
        ActivationJournalError, ActivationMode, ActivationProcessDriver, ActivationPump,
        ActivationReceipt, ActivationTransport, ActiveTurnIntent, AdapterPump, BoundedThread,
        CancelDispatchObservation, CapacityScope, CompletedActivationDriverParts,
        CoordinatorActivationHandoff, CoordinatorActivationJournal, DriverClock, DriverError,
        DriverMailbox, DriverMailboxError, EgressTransport, HostError, HostOutcome,
        HostPromptIntent, HostState, IdleActivationParts, JournalError, JournalHandle, JournalLane,
        JournalRunner, LiveCapacityError, LiveCapacityLease, LiveCapacityPool, LiveRuntimeEngine,
        LiveRuntimePort, LiveWrite, NormalizerInput, NotificationError, NotificationSink,
        NotificationSinkFuture, PrepareDispatch, PreparedProcessWrite, ProcessAdapterDriver,
        ProcessTreeControl, ProjectIntentAuthority, ProjectionMailbox, ProjectionNotifier,
        ProjectionPublishError, ProjectionPublishStatus, ProjectionPublisher, PublishOutcome,
        PumpIntent, RuntimeHost, SendCoordinator, SessionCoordinator, SessionTreeLease,
        SqliteAdapterBatchJournal, StdinTransport, SystemDriverClock, TeardownCause,
        ThreadWaitError, TreeLeaseOwner, ZeroProcessProof, normalize, normalized_payload_bytes,
        observe_process_live_port_cancel_at_capacity, protocol_failure_requests_tree_exit,
    };
    #[cfg(all(test, windows, feature = "fixture"))]
    pub(crate) use sage_acp_runtime::{
        ActivationDriverError, ActiveCloseBeginState, BlockingStdoutReader,
    };
}
pub mod semantic_ingress;
pub mod service;
#[cfg(all(test, feature = "fixture"))]
mod store_fixtures;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
pub mod transcript_quote;
pub mod turn_undo;

#[cfg(test)]
mod wire_contract;
#[cfg(test)]
mod wire_replay;

#[cfg(test)]
mod tests {
    mod access_policy;
    mod command_marker;
    mod contract;
    mod mcp_wire;
    mod permission_requests;
    mod render_parity;
    mod session_action;
    pub(crate) mod store;
    mod transport_decode;
}
