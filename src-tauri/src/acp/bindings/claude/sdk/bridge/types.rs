use serde_json::Value;

use crate::acp::bindings::claude::sdk::config::SessionSettings;
use sage_acp_protocol::intent::{
    NormalizedPlanEntry, PermissionOptionKind, session_event::SessionScopedEvent,
    user_input::UserInputRequest,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(in crate::acp::bindings::claude::sdk) enum BridgeError {
    #[error("Claude Code sent a frame Sage cannot map")]
    Frame,
    #[error("the session sent a request Claude Code has no equivalent for")]
    Unsupported,
    #[error("too many Claude Code requests are pending")]
    Capacity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::acp::bindings::claude::sdk) enum AuthFailureKind {
    AuthenticationFailed,
    OAuthOrgNotAllowed,
    AccountOnHold,
    AuthStatus(String),
}

impl AuthFailureKind {
    pub(in crate::acp::bindings::claude::sdk) fn parse(error: &str) -> Option<Self> {
        match error {
            "authentication_failed" => Some(Self::AuthenticationFailed),
            "oauth_org_not_allowed" => Some(Self::OAuthOrgNotAllowed),
            "account_on_hold" => Some(Self::AccountOnHold),
            _ => None,
        }
    }

    pub(in crate::acp::bindings::claude::sdk) fn default_message(&self) -> &str {
        match self {
            Self::AuthenticationFailed => "Not logged in · Please run /login",
            Self::OAuthOrgNotAllowed => {
                "Your organization does not allow OAuth access to Claude Code."
            }
            Self::AccountOnHold => "Your Claude account is on hold.",
            Self::AuthStatus(message) => message.as_str(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::acp::bindings::claude::sdk) enum FailedPending {
    Initialize,
    Session,
    Mode,
    Option,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::acp::bindings::claude::sdk) enum TurnOutcome {
    Completed,
    Cancelled,
    MaxTokens { detail: String },
    MaxTurns { detail: String },
    Refusal { detail: String },
    Failed { detail: String },
    AuthRequired { detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::acp::bindings::claude::sdk) struct PermissionChoice {
    pub(in crate::acp::bindings::claude::sdk) id: String,
    pub(in crate::acp::bindings::claude::sdk) label: String,
    pub(in crate::acp::bindings::claude::sdk) kind: PermissionOptionKind,
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::acp::bindings::claude::sdk) struct PermissionAsk {
    pub(in crate::acp::bindings::claude::sdk) wire_id: String,
    pub(in crate::acp::bindings::claude::sdk) tool_call_id: String,
    pub(in crate::acp::bindings::claude::sdk) tool_name: String,
    pub(in crate::acp::bindings::claude::sdk) input: Value,
    pub(in crate::acp::bindings::claude::sdk) title: Option<String>,
    pub(in crate::acp::bindings::claude::sdk) display_name: Option<String>,
    pub(in crate::acp::bindings::claude::sdk) description: Option<String>,
    pub(in crate::acp::bindings::claude::sdk) decision_reason: Option<String>,
    pub(in crate::acp::bindings::claude::sdk) blocked_path: Option<String>,
    pub(in crate::acp::bindings::claude::sdk) options: Vec<PermissionChoice>,
    pub(in crate::acp::bindings::claude::sdk) plan_exit: bool,
    pub(in crate::acp::bindings::claude::sdk) user_input: Option<UserInputRequest>,
    pub(in crate::acp::bindings::claude::sdk) elicitation_title: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::acp::bindings::claude::sdk) enum ChildOutcome {
    Completed,
    Failed,
    Stopped,
}

impl ChildOutcome {
    pub(in crate::acp::bindings::claude::sdk) fn settled(status: Option<&str>) -> Self {
        match status {
            Some("completed") => Self::Completed,
            Some("killed" | "stopped") => Self::Stopped,
            _ => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::acp::bindings::claude::sdk) enum BridgeChildEvent {
    Spawned {
        key: String,
        label: String,
        prompt: String,
        model: Option<String>,
    },
    Text {
        key: String,
        item_id: String,
        text: String,
    },
    ToolStart {
        key: String,
        id: String,
        name: String,
        input: Value,
    },
    ToolFinish {
        key: String,
        id: String,
        name: String,
        failed: bool,
        text: Option<String>,
    },
    Ended {
        key: String,
        outcome: ChildOutcome,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::acp::bindings::claude::sdk) enum BridgeEvent {
    Initialized {
        settings: SessionSettings,
        commands: Vec<crate::acp::slash_commands::AvailableCommand>,
    },
    SessionReady {
        commands: Vec<crate::acp::slash_commands::AvailableCommand>,
    },
    CommandsUpdated(Vec<crate::acp::slash_commands::AvailableCommand>),
    ModeUpdated(String),
    ConfigUpdated(SessionSettings),
    PendingFailed {
        pending: FailedPending,
        message: String,
    },
    Text {
        item_id: Option<String>,
        text: String,
        complete: bool,
    },
    Thought {
        text: String,
    },
    Plan(Vec<NormalizedPlanEntry>),
    ToolStart {
        id: String,
        name: String,
        input: Value,
    },
    ToolInputStart {
        id: String,
        name: String,
    },
    ToolInputDelta {
        id: String,
        partial_json: String,
    },
    ToolInputStop {
        id: String,
    },
    ToolRunning {
        id: String,
    },
    ToolProgress {
        id: String,
        output: Option<String>,
        progress: Option<String>,
    },
    ToolFinish {
        id: String,
        name: String,
        failed: bool,
        text: Option<String>,
        exit_code: Option<i32>,
        original_file: Option<String>,
        images: Vec<sage_acp_protocol::intent::NormalizedPayload>,
    },
    PermissionAsk(Box<PermissionAsk>),
    PermissionWithdrawn(String),
    Usage {
        used: u64,
        size: Option<u64>,
    },
    RateLimitWindow {
        limit_reached: bool,
        window: sage_acp_protocol::usage::UsageWindow,
    },
    TurnSpend(sage_acp_protocol::usage::TurnSpendReport),
    TurnEnd {
        client_request_id: String,
        outcome: TurnOutcome,
    },
    AuthRequired {
        detail: String,
    },
}

#[derive(Debug, Default, PartialEq)]
pub(in crate::acp::bindings::claude::sdk) struct Inbound {
    pub(in crate::acp::bindings::claude::sdk) events: Vec<BridgeEvent>,
    pub(in crate::acp::bindings::claude::sdk) replies: Vec<Value>,
    pub(in crate::acp::bindings::claude::sdk) session: Vec<SessionScopedEvent>,
    pub(in crate::acp::bindings::claude::sdk) native: Option<crate::acp::goal::NativeRpcReply>,
    pub(in crate::acp::bindings::claude::sdk) usage: Option<super::usage::UsageReply>,
    pub(in crate::acp::bindings::claude::sdk) children: Vec<BridgeChildEvent>,
    /// Mid-turn messages, by id: taken up (or queued to be), or not.
    pub(in crate::acp::bindings::claude::sdk) steers: Vec<(String, bool)>,
    /// Claude Code started a run of its own (after a background task ended)
    /// or asked for an approval with no turn open: the frame opens a turn,
    /// which `adopt` names, or `decline` refuses.
    pub(in crate::acp::bindings::claude::sdk) started: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::acp::bindings::claude::sdk) enum Sent {
    Prompt,
    Control(String),
    Answer(String),
    Steer(String),
}
