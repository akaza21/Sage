use sage_acp_core::AdapterRuntimeError;

use super::batch_journal::{JournalRejectReason, PumpJournalError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeardownReason {
    AlreadyTearingDown,
    PendingPermissionLimit,
    OpenPermissionAtTurnEnd,
    JournalRejected(JournalRejectReason),
    ReceiptMismatch,
    MandatoryCommitFailed,
    MandatoryEgressFailed,
    EgressResolutionFailed,
    IdleEgressFailed,
    DeferredFlushFailed,
    CancelFailed,
    PermissionStateMismatch,
    ProvisionalTurnExpired,
    CompletionNotReady,
    ReplyUndeliverable,
}

impl TeardownReason {
    pub fn class(self) -> &'static str {
        match self {
            Self::AlreadyTearingDown => "alreadyTearingDown",
            Self::PendingPermissionLimit => "pendingPermissionLimit",
            Self::OpenPermissionAtTurnEnd => "openPermissionAtTurnEnd",
            Self::JournalRejected(reason) => reason.as_str(),
            Self::ReceiptMismatch => "receiptMismatch",
            Self::MandatoryCommitFailed => "mandatoryCommitFailed",
            Self::MandatoryEgressFailed => "mandatoryEgressFailed",
            Self::EgressResolutionFailed => "egressResolutionFailed",
            Self::IdleEgressFailed => "idleEgressFailed",
            Self::DeferredFlushFailed => "deferredFlushFailed",
            Self::CancelFailed => "cancelFailed",
            Self::PermissionStateMismatch => "permissionStateMismatch",
            Self::ProvisionalTurnExpired => "provisionalTurnExpired",
            Self::CompletionNotReady => "completionNotReady",
            Self::ReplyUndeliverable => "replyUndeliverable",
        }
    }

    pub fn resource(self) -> Option<&'static str> {
        match self {
            Self::PendingPermissionLimit | Self::OpenPermissionAtTurnEnd => Some("permissions"),
            Self::JournalRejected(_) => Some("journal"),
            Self::MandatoryCommitFailed
            | Self::MandatoryEgressFailed
            | Self::EgressResolutionFailed
            | Self::IdleEgressFailed
            | Self::ReplyUndeliverable => Some("egress"),
            Self::DeferredFlushFailed => Some("coalescer"),
            Self::ProvisionalTurnExpired => Some("turn"),
            _ => None,
        }
    }

    pub fn summary(self) -> &'static str {
        match self {
            Self::PendingPermissionLimit => "pending server permission requests exceeded the cap",
            Self::OpenPermissionAtTurnEnd => "turn ended while a permission request remained open",
            Self::JournalRejected(_) => "durable adapter journal rejected the batch",
            Self::ReceiptMismatch => "durable journal receipt disagreed with turn state",
            Self::MandatoryCommitFailed | Self::MandatoryEgressFailed => {
                "mandatory permission deny could not be delivered"
            }
            Self::EgressResolutionFailed => "adapter egress state machine rejected the transition",
            Self::IdleEgressFailed => "idle egress write failed",
            Self::DeferredFlushFailed => "deferred adapter batch could not be flushed",
            Self::CancelFailed => "pending permission cancellation failed",
            Self::PermissionStateMismatch => "pending permission state was inconsistent",
            Self::ProvisionalTurnExpired => "the agent took the message but did not start on it",
            Self::CompletionNotReady => "completed turn handoff was not ready",
            Self::ReplyUndeliverable => "harness reply could not be delivered",
            Self::AlreadyTearingDown => "adapter runtime is tearing down fail closed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NonfatalRefusal {
    #[error("the harness rejected the session configuration mutation")]
    ConfigMutation,
    #[error("the harness rejected the native Goal mutation")]
    GoalMutation,
    #[error("the harness requires sign-in before it can continue")]
    SignIn,
}

impl NonfatalRefusal {
    pub fn from_adapter(error: &AdapterRuntimeError) -> Option<Self> {
        match error {
            AdapterRuntimeError::ConfigMutationRejected => Some(Self::ConfigMutation),
            AdapterRuntimeError::GoalMutationRejected => Some(Self::GoalMutation),
            AdapterRuntimeError::SignInRequired => Some(Self::SignIn),
            _ => None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AdapterPumpError {
    #[error("adapter event or command has stale or foreign intent")]
    Intent,
    #[error("there is no exact active Turn for cancellation")]
    NoActiveTurn,
    #[error("the harness withdrew the permission request before its answer was sent")]
    PermissionWithdrawn,
    #[error("adapter runtime is tearing down fail closed ({0:?})")]
    TeardownRequired(TeardownReason),
    #[error("adapter batch exceeds a frozen count or actual-byte limit")]
    BatchCapacity,
    #[error("adapter egress is backpressured at its bounded capacity")]
    Backpressure,
    #[error("durable adapter journal failed")]
    Journal(#[from] PumpJournalError),
    #[error("projection ownership changed; authoritative bootstrap is required")]
    BootstrapRequired,
    #[error("projection delivery failed; authoritative recovery is required")]
    RecoveryRequired,
    #[error("{0}")]
    Frame(#[from] sage_acp_core::FrameFailure),
    #[error(transparent)]
    Refused(#[from] NonfatalRefusal),
    #[error(transparent)]
    Adapter(#[from] AdapterRuntimeError),
}
