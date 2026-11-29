use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::acp::{
    process::{StdinEndpoint, TreeControl, TreeExit, ZeroProcessToken},
    runtime::{EgressTransport, NonfatalRefusal, SessionTreeLease},
    transport::{FrameWriteOutcome, OutboundFrame},
};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_process::error::LaunchError;

use super::MailboxError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DispatchSource {
    Activation,
    Ingress,
    Prompt,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FirstDeliveryUnknown {
    pub(crate) source: DispatchSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TeardownCause {
    ReaderEof,
    ReaderIo,
    ProcessExit,
    ProtocolFailure,
    PumpFailure,
    MandatoryDenyFailure,
    DeliveryUnknown,
    RefusedVersion {
        observed: sage_acp_protocol::contract::RequiredText<64>,
    },
    HostTermination,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TeardownDetail {
    Exit(TreeExit),
    Summary(&'static str),
    Frame(crate::acp::transport::FrameFailure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PendingExit {
    pub(crate) exit: Option<TreeExit>,
    pub(crate) deadline_millis: i64,
    pub(crate) termination_requested: bool,
}

impl From<TeardownCause> for sage_acp_protocol::lifecycle::TurnTerminalReason {
    fn from(value: TeardownCause) -> Self {
        match value {
            TeardownCause::ProtocolFailure => Self::ProtocolError,
            TeardownCause::ProcessExit | TeardownCause::ReaderEof | TeardownCause::ReaderIo => {
                Self::HarnessExited
            }
            TeardownCause::HostTermination => Self::CancelledByUser,
            TeardownCause::RefusedVersion { .. } => Self::RefusedVersion,
            TeardownCause::PumpFailure
            | TeardownCause::MandatoryDenyFailure
            | TeardownCause::DeliveryUnknown => Self::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DriverError {
    IdentityMismatch,
    Mailbox(MailboxError),
    RejectedIntent,
    Refused(NonfatalRefusal),
    TeardownRequired(TeardownCause),
    Tree,
    NotReusable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct DriverProgress {
    pub(crate) accepted_frames: usize,
    pub(crate) deferred_flushes: usize,
    pub(crate) written_frames: usize,
    pub(crate) cancelled_permission_frames: usize,
    pub(crate) zero_byte_failures: usize,
    pub(crate) rejected_controls: usize,
    /// The adapter holds the cancel until the harness names the Turn.
    pub(crate) cancel_deferred: bool,
}

pub(crate) trait DriverClock: Send + Sync {
    fn now_millis(&self) -> i64;
}

pub(crate) struct SystemDriverClock;

impl DriverClock for SystemDriverClock {
    fn now_millis(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|value| i64::try_from(value.as_millis()).ok())
            .unwrap_or(i64::MAX)
    }
}

pub(crate) trait StdinTransport: EgressTransport {
    fn close(&mut self);
}

impl EgressTransport for StdinEndpoint {
    fn write(&mut self, frame: &OutboundFrame) -> FrameWriteOutcome {
        self.write_frame(frame)
    }
}

impl StdinTransport for StdinEndpoint {
    fn close(&mut self) {
        StdinEndpoint::close(self);
    }
}

pub(crate) trait ProcessTreeControl {
    type ZeroProof;

    fn request_termination(&self, reason: TreeExit) -> Result<(), LaunchError>;
    /// An intentional close: the harness's stdin is already closed, and it
    /// is left [`EXIT_GRACE`](crate::acp::process::graceful_exit::EXIT_GRACE)
    /// to exit on its own before the tree is killed.
    fn request_graceful_termination(&self, reason: TreeExit) -> Result<(), LaunchError> {
        self.request_termination(reason)
    }
    fn wait_root_exit(&self) -> Result<TreeExit, LaunchError>;
    fn log_wait_handle_observation(&self, _: &'static str) {}
    fn observe_root_exit(&self) -> Result<TreeExit, LaunchError> {
        self.wait_root_exit()
    }
    fn wait_zero(&self) -> Result<(TreeExit, Self::ZeroProof), LaunchError>;
    /// The stderr position a turn starts at; errors written before it
    /// belong to earlier turns of the same harness.
    fn stderr_watermark(&self) -> Option<u64> {
        None
    }
    /// The harness's own JSON-RPC error written to stderr at or after
    /// `watermark`, read once Sage has asked the exited tree to terminate:
    /// the drain settles as the tree dies, or `deadline` passes and the
    /// error read so far is used.
    fn harness_error(&self, _deadline: Instant, _watermark: u64) -> Option<String> {
        None
    }
}

pub(crate) trait CoordinatorZeroToken {
    fn try_into_coordinator_proof(
        self,
        owner: RuntimeOwner,
    ) -> Result<crate::acp::runtime::ZeroProcessProof, (Self, DriverError)>
    where
        Self: Sized;
}

impl CoordinatorZeroToken for ZeroProcessToken {
    fn try_into_coordinator_proof(
        self,
        owner: RuntimeOwner,
    ) -> Result<crate::acp::runtime::ZeroProcessProof, (Self, DriverError)> {
        match crate::acp::runtime::ZeroProcessProof::from_supervisor(owner, &self) {
            Ok(proof) => Ok(proof),
            Err(_) => Err((self, DriverError::IdentityMismatch)),
        }
    }
}

#[cfg(test)]
impl CoordinatorZeroToken for () {
    fn try_into_coordinator_proof(
        self,
        owner: RuntimeOwner,
    ) -> Result<crate::acp::runtime::ZeroProcessProof, (Self, DriverError)> {
        Ok(crate::acp::runtime::ZeroProcessProof::confirmed(owner))
    }
}

impl ProcessTreeControl for TreeControl {
    type ZeroProof = ZeroProcessToken;

    fn request_termination(&self, reason: TreeExit) -> Result<(), LaunchError> {
        TreeControl::request_termination(self, reason)
    }

    fn request_graceful_termination(&self, reason: TreeExit) -> Result<(), LaunchError> {
        TreeControl::request_graceful_termination(
            self,
            reason,
            crate::acp::process::graceful_exit::EXIT_GRACE,
        )
    }

    fn wait_root_exit(&self) -> Result<TreeExit, LaunchError> {
        TreeControl::wait_root_exit(self)
    }

    fn log_wait_handle_observation(&self, checkpoint: &'static str) {
        TreeControl::log_wait_handle_observation(self, checkpoint);
    }

    fn observe_root_exit(&self) -> Result<TreeExit, LaunchError> {
        TreeControl::observe_root_exit(self)
    }

    fn wait_zero(&self) -> Result<(TreeExit, Self::ZeroProof), LaunchError> {
        TreeControl::wait_zero(self)
    }

    fn stderr_watermark(&self) -> Option<u64> {
        TreeControl::stderr_watermark(self)
    }

    fn harness_error(&self, deadline: Instant, watermark: u64) -> Option<String> {
        TreeControl::harness_error(self, deadline, watermark)
    }
}

pub(crate) trait TreeLeaseOwner {
    fn runtime_owner(&self) -> &RuntimeOwner;
}

impl TreeLeaseOwner for SessionTreeLease {
    fn runtime_owner(&self) -> &RuntimeOwner {
        self.owner()
    }
}

pub(super) fn tree_exit(cause: TeardownCause) -> TreeExit {
    match cause {
        TeardownCause::ReaderEof | TeardownCause::ProcessExit => TreeExit::Exited { code: None },
        TeardownCause::HostTermination => TreeExit::Cancelled,
        TeardownCause::ProtocolFailure
        | TeardownCause::PumpFailure
        | TeardownCause::MandatoryDenyFailure
        | TeardownCause::DeliveryUnknown
        | TeardownCause::RefusedVersion { .. }
        | TeardownCause::ReaderIo => TreeExit::ProtocolFailure,
    }
}
