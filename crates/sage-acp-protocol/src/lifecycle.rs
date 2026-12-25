use sage_core::text_enum;
use serde::{Deserialize, Serialize};

text_enum! {
    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum SessionState {
        Created => "created",
        Starting => "starting",
        Ready => "ready",
        Active => "active",
        Recovering => "recovering",
        Closing => "closing",
        Closed => "closed",
        Failed => "failed",
        Incompatible => "incompatible",
    }
}

impl SessionState {
    pub fn can_transition_to(self, next: Self) -> bool {
        use SessionState::*;
        matches!(
            (self, next),
            (Created, Starting | Closing)
                | (Starting, Created | Ready | Incompatible | Failed | Closing)
                | (Ready, Active | Recovering | Closing | Failed)
                | (Active, Ready | Recovering | Closing | Failed)
                | (Recovering, Ready | Incompatible | Failed | Closing)
                | (Closing, Closed | Failed)
        )
    }
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Closed | Self::Failed | Self::Incompatible)
    }
}

text_enum! {
    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum Residency {
        Hot => "hot",
        Cold => "cold",
    }
}

text_enum! {
    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum TurnState {
        Queued => "queued",
        Sending => "sending",
        Running => "running",
        WaitingModel => "waitingModel",
        WaitingTool => "waitingTool",
        WaitingApproval => "waitingApproval",
        WaitingUser => "waitingUser",
        Cancelling => "cancelling",
        Completed => "completed",
        Interrupted => "interrupted",
        Cancelled => "cancelled",
        Failed => "failed",
        DeliveryUnknown => "deliveryUnknown",
    }
}

text_enum! {
    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum TurnTerminalReason {
        AuthRequired => "authRequired",
        HarnessExited => "harnessExited",
        ProtocolError => "protocolError",
        CancelledByUser => "cancelledByUser",
        AppClosed => "appClosed",
        RefusedVersion => "refusedVersion",
        Timeout => "timeout",
        UsageLimit => "usageLimit",
        Other => "other",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnTerminalOutcome {
    pub reason: TurnTerminalReason,
    pub message: Option<String>,
    pub remediation: Option<String>,
    pub resets_at_ms: Option<i64>,
}

impl From<TurnTerminalReason> for TurnTerminalOutcome {
    fn from(reason: TurnTerminalReason) -> Self {
        Self {
            reason,
            message: None,
            remediation: None,
            resets_at_ms: None,
        }
    }
}

impl TurnState {
    pub fn can_transition_to(self, next: Self) -> bool {
        use TurnState::*;
        match self {
            Queued => matches!(next, Sending | Cancelled),
            Sending => matches!(
                next,
                Running | Cancelling | Cancelled | Failed | DeliveryUnknown
            ),
            Running => matches!(
                next,
                WaitingModel
                    | WaitingTool
                    | WaitingApproval
                    | WaitingUser
                    | Cancelling
                    | Completed
                    | Interrupted
                    | Cancelled
                    | Failed
            ),
            WaitingModel | WaitingTool | WaitingApproval | WaitingUser => matches!(
                next,
                Running | Cancelling | Completed | Interrupted | Cancelled | Failed
            ),
            Cancelling => matches!(next, Cancelled | Interrupted | Failed | DeliveryUnknown),
            Completed | Interrupted | Cancelled | Failed | DeliveryUnknown => false,
        }
    }
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed
                | Self::Interrupted
                | Self::Cancelled
                | Self::Failed
                | Self::DeliveryUnknown
        )
    }
    /// Outcomes Sage may announce natively. Migration 022 admits a notice
    /// receipt for exactly these states; a user cancel or interrupt is silent.
    pub fn is_notified_outcome(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::DeliveryUnknown)
    }
}

text_enum! {
    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum DeliveryState {
        NotWritten => "notWritten",
        Writing => "writing",
        ZeroBytes => "zeroBytes",
        PossibleBytes => "possibleBytes",
        CompleteBytes => "completeBytes",
        Correlated => "correlated",
    }
}

text_enum! {
    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum ItemLifecycle {
        Started => "started",
        Streaming => "streaming",
        Completed => "completed",
        Failed => "failed",
        Cancelled => "cancelled",
        Unsupported => "unsupported",
    }
}

impl ItemLifecycle {
    pub fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (
                Self::Started,
                Self::Streaming
                    | Self::Completed
                    | Self::Failed
                    | Self::Cancelled
                    | Self::Unsupported
            ) | (
                Self::Streaming,
                Self::Completed | Self::Failed | Self::Cancelled | Self::Unsupported
            )
        )
    }
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Cancelled | Self::Unsupported
        )
    }
}

text_enum! {
    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum ToolState {
        Pending => "pending",
        InProgress => "inProgress",
        WaitingForApproval => "waitingForApproval",
        Completed => "completed",
        Failed => "failed",
        Declined => "declined",
        Cancelled => "cancelled",
    }
}

impl ToolState {
    pub fn can_transition_to(self, next: Self) -> bool {
        use ToolState::*;
        matches!(
            (self, next),
            (
                Pending,
                InProgress | WaitingForApproval | Completed | Failed | Declined | Cancelled
            ) | (
                InProgress,
                WaitingForApproval | Completed | Failed | Declined | Cancelled
            ) | (
                WaitingForApproval,
                InProgress | Completed | Failed | Declined | Cancelled
            )
        )
    }
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Declined | Self::Cancelled
        )
    }
}

text_enum! {
    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum ItemKind {
        Text => "text",
        ThoughtSummary => "thoughtSummary",
        Plan => "plan",
        CompactionNotice => "compactionNotice",
        ToolCall => "toolCall",
        FileChangeDiff => "fileChangeDiff",
        Image => "image",
        Usage => "usage",
        PermissionRequest => "permissionRequest",
        Error => "error",
        Unsupported => "unsupported",
        Collaboration => "collaboration",
    }
}

text_enum! {
    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum ServerRequestState {
        Received => "received",
        Asked => "asked",
        AllowPending => "allowPending",
        AllowCommitted => "allowCommitted",
        DeclinePending => "declinePending",
        DeclineCommitted => "declineCommitted",
        ResponseQueued => "responseQueued",
        ResolvedAllowed => "resolvedAllowed",
        ResolvedDeclined => "resolvedDeclined",
        Cancelled => "cancelled",
    }
}

impl ServerRequestState {
    pub fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (
                Self::Received,
                Self::Asked | Self::AllowPending | Self::DeclinePending | Self::Cancelled
            ) | (
                Self::Asked,
                Self::AllowPending | Self::DeclinePending | Self::Cancelled
            ) | (Self::AllowPending, Self::AllowCommitted)
                | (Self::AllowCommitted, Self::ResponseQueued)
                | (Self::DeclinePending, Self::DeclineCommitted)
                | (Self::DeclineCommitted, Self::ResponseQueued)
                | (
                    Self::ResponseQueued,
                    Self::ResolvedAllowed | Self::ResolvedDeclined
                )
        )
    }
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::ResolvedAllowed | Self::ResolvedDeclined | Self::Cancelled
        )
    }
}

text_enum! {
    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum ActivityLifecycle {
        Observed => "observed",
        Active => "active",
        Completed => "completed",
        Failed => "failed",
        Cancelled => "cancelled",
        Unsupported => "unsupported",
    }
}

impl ActivityLifecycle {
    pub fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (
                Self::Observed,
                Self::Active | Self::Completed | Self::Failed | Self::Cancelled | Self::Unsupported
            ) | (
                Self::Active,
                Self::Completed | Self::Failed | Self::Cancelled | Self::Unsupported
            )
        )
    }
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Cancelled | Self::Unsupported
        )
    }
}

#[cfg(test)]
#[path = "tests/cancelled_permission_tests.rs"]
mod cancelled_permission_tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalUpdate {
    Apply,
    NoOp,
    Conflict,
}

pub fn classify_terminal<T: Eq>(current: Option<&T>, incoming: &T) -> TerminalUpdate {
    match current {
        None => TerminalUpdate::Apply,
        Some(current) if current == incoming => TerminalUpdate::NoOp,
        Some(_) => TerminalUpdate::Conflict,
    }
}
