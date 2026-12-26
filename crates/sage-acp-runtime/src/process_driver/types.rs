use std::{
    marker::PhantomData,
    time::{Duration, Instant},
};

use crate::{NonfatalRefusal, SessionCoordinatorError, SessionTreeLease, ZeroProcessProof};
use sage_acp_core::{
    EgressTransport, HarnessAdapter, ResourceMapper, StdinEndpoint, TreeControl, TreeExit,
    ZeroProcessToken,
};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_process::error::LaunchError;

use super::MailboxError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TeardownCause {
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
    SessionNotFound,
    SignInRequired,
    HostTermination,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StructuredTeardown {
    pub class: &'static str,
    pub resource: Option<&'static str>,
    pub limit: Option<u64>,
    pub summary: &'static str,
}

impl StructuredTeardown {
    pub(crate) fn message(&self) -> String {
        if self.class == "harnessTurnRefused" {
            return self.summary.to_owned();
        }
        let mut parts = Vec::with_capacity(3);
        parts.push(format!("class: {}", self.class));
        if let Some(resource) = self.resource {
            parts.push(format!("resource: {resource}"));
        }
        if let Some(limit) = self.limit {
            parts.push(format!("limit: {limit}"));
        }
        format!("{} ({})", self.summary, parts.join(", "))
    }

    pub(crate) fn remediation(&self) -> Option<&'static str> {
        match self.class {
            "harnessTurnRefused" => None,
            "batchCapacity"
            | "backpressure"
            | "pendingPermissionLimit"
            | "openPermissionAtTurnEnd" => Some("Start a new turn or chat."),
            "journalCommitUnknown" | "bootstrapRequired" | "recoveryRequired" => {
                Some("Reload the chat or start a new turn.")
            }
            "frame" | "replyUndeliverable" => {
                Some("Retry the turn; if it repeats, check the harness version.")
            }
            _ => Some("Retry the turn or start a new chat."),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TeardownDetail {
    Exit(TreeExit),
    Structured(StructuredTeardown),
    Frame(sage_acp_core::FrameFailure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PendingExit {
    pub exit: Option<TreeExit>,
    pub deadline_millis: i64,
    pub termination_requested: bool,
}

impl PendingExit {
    pub(super) fn record_exit(
        pending: &mut Option<Self>,
        exit: TreeExit,
        now_millis: i64,
        stdin: &mut impl StdinTransport,
        control: &impl ProcessTreeControl,
    ) {
        let deadline_millis = match pending {
            Some(Self { exit: Some(_), .. }) => return,
            Some(_) => now_millis,
            None => cleanup_deadline(now_millis),
        };
        stdin.close();
        *pending = Some(Self {
            exit: Some(exit),
            deadline_millis,
            termination_requested: control.request_termination(exit).is_ok(),
        });
    }

    pub(super) fn after_reader_eof(now_millis: i64) -> Self {
        Self {
            exit: None,
            deadline_millis: cleanup_deadline(now_millis),
            termination_requested: false,
        }
    }
}

fn cleanup_deadline(now_millis: i64) -> i64 {
    i64::try_from(sage_core::limits::LIMITS.deadlines_ms.tree_termination)
        .map_or(i64::MAX, |budget| now_millis.saturating_add(budget))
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
            | TeardownCause::SessionNotFound
            | TeardownCause::SignInRequired
            | TeardownCause::DeliveryUnknown => Self::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverError {
    IdentityMismatch,
    Mailbox(MailboxError),
    RejectedIntent,
    PermissionWithdrawn,
    Refused(NonfatalRefusal),
    TeardownRequired(TeardownCause),
    Tree,
    NotReusable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DriverProgress {
    pub accepted_frames: usize,
    pub deferred_flushes: usize,
    pub written_frames: usize,
    pub cancelled_permission_frames: usize,
    pub zero_byte_failures: usize,
    pub rejected_controls: usize,
    pub cancel_deferred: bool,
}

pub trait DriverClock: Send + Sync {
    fn now_millis(&self) -> i64;
}

pub struct SystemDriverClock;

impl DriverClock for SystemDriverClock {
    fn now_millis(&self) -> i64 {
        sage_core::time::now_millis()
    }
}

pub trait StdinTransport: EgressTransport + Send + 'static {
    fn close(&mut self);
}

impl StdinTransport for StdinEndpoint {
    fn close(&mut self) {
        StdinEndpoint::close(self);
    }
}

pub const EXIT_OBSERVED: &str = "acp.process_exit_watcher.attached";

pub trait ProcessTreeControl {
    type ZeroProof: CoordinatorZeroToken;

    fn request_termination(&self, reason: TreeExit) -> Result<(), LaunchError>;
    fn request_graceful_termination(
        &self,
        reason: TreeExit,
        _grace: Duration,
    ) -> Result<(), LaunchError> {
        self.request_termination(reason)
    }
    fn observe_root_exit(&self) -> Result<TreeExit, LaunchError>;
    fn wait_zero(&self) -> Result<(TreeExit, Self::ZeroProof), LaunchError>;
    fn stderr_watermark(&self) -> Option<u64> {
        None
    }
    fn harness_error(&self, _deadline: Instant, _watermark: u64) -> Option<String> {
        None
    }
}

/// What one harness process is made of. Production runs each harness on its
/// own or on a shared process tree, tests on stand-ins.
pub trait HarnessProcess: 'static {
    type Adapter: HarnessAdapter + Send + 'static;
    type Resources: ResourceMapper + Send + 'static;
    type Input: StdinTransport;
    type Tree: ProcessTreeControl + Clone + Send + 'static;
}

pub struct ProcessOf<Adapter, Resources, Input, Tree>(
    PhantomData<(Adapter, Resources, Input, Tree)>,
);

impl<
    Adapter: HarnessAdapter + Send + 'static,
    Resources: ResourceMapper + Send + 'static,
    Input: StdinTransport,
    Tree: ProcessTreeControl + Clone + Send + 'static,
> HarnessProcess for ProcessOf<Adapter, Resources, Input, Tree>
{
    type Adapter = Adapter;
    type Resources = Resources;
    type Input = Input;
    type Tree = Tree;
}

pub(crate) type ZeroProofOf<H> = <<H as HarnessProcess>::Tree as ProcessTreeControl>::ZeroProof;

pub trait CoordinatorZeroToken {
    fn coordinator_proof(
        &self,
        owner: RuntimeOwner,
    ) -> Result<ZeroProcessProof, SessionCoordinatorError>;
}

impl CoordinatorZeroToken for ZeroProcessToken {
    fn coordinator_proof(
        &self,
        owner: RuntimeOwner,
    ) -> Result<ZeroProcessProof, SessionCoordinatorError> {
        ZeroProcessProof::from_supervisor(owner, self)
    }
}

#[cfg(test)]
impl CoordinatorZeroToken for () {
    fn coordinator_proof(
        &self,
        owner: RuntimeOwner,
    ) -> Result<ZeroProcessProof, SessionCoordinatorError> {
        Ok(ZeroProcessProof::confirmed(owner))
    }
}

impl ProcessTreeControl for TreeControl {
    type ZeroProof = ZeroProcessToken;

    fn request_termination(&self, reason: TreeExit) -> Result<(), LaunchError> {
        TreeControl::request_termination(self, reason)
    }

    fn request_graceful_termination(
        &self,
        reason: TreeExit,
        grace: Duration,
    ) -> Result<(), LaunchError> {
        TreeControl::request_graceful_termination(self, reason, grace)
    }

    fn observe_root_exit(&self) -> Result<TreeExit, LaunchError> {
        self.log_wait_handle_observation(EXIT_OBSERVED);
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

pub trait TreeLeaseOwner {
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
        | TeardownCause::SessionNotFound
        | TeardownCause::SignInRequired
        | TeardownCause::ReaderIo => TreeExit::ProtocolFailure,
    }
}
