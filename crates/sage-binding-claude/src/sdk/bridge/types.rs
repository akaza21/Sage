use serde_json::Value;

use crate::sdk::config::SessionSettings;
use sage_acp_protocol::intent::{
    NormalizedPlanEntry, PermissionOptionKind, session_event::SessionScopedEvent,
    user_input::UserInputRequest,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(in crate::sdk) enum BridgeError {
    #[error("Claude Code sent a frame Sage cannot map")]
    Frame,
    #[error("the session sent a request Claude Code has no equivalent for")]
    Unsupported,
    #[error("too many Claude Code requests are pending")]
    Capacity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::sdk) enum AuthFailureKind {
    AuthenticationFailed,
    OAuthOrgNotAllowed,
    AccountOnHold,
    AuthStatus(String),
}

impl AuthFailureKind {
    pub(in crate::sdk) fn parse(error: &str) -> Option<Self> {
        match error {
            "authentication_failed" => Some(Self::AuthenticationFailed),
            "oauth_org_not_allowed" => Some(Self::OAuthOrgNotAllowed),
            "account_on_hold" => Some(Self::AccountOnHold),
            _ => None,
        }
    }

    pub(in crate::sdk) fn default_message(&self) -> &str {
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
pub(in crate::sdk) enum FailedPending {
    Initialize,
    Session,
    Mode,
    Option,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::sdk) enum TurnOutcome {
    Completed,
    Cancelled,
    MaxTokens { detail: String },
    MaxTurns { detail: String },
    Refusal { detail: String },
    Failed { detail: String },
    AuthRequired { detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::sdk) struct PermissionChoice {
    pub(in crate::sdk) id: String,
    pub(in crate::sdk) label: String,
    pub(in crate::sdk) kind: PermissionOptionKind,
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::sdk) struct PermissionAsk {
    pub(in crate::sdk) wire_id: String,
    pub(in crate::sdk) tool_call_id: String,
    pub(in crate::sdk) tool_name: String,
    pub(in crate::sdk) input: Value,
    pub(in crate::sdk) title: Option<String>,
    pub(in crate::sdk) display_name: Option<String>,
    pub(in crate::sdk) description: Option<String>,
    pub(in crate::sdk) decision_reason: Option<String>,
    pub(in crate::sdk) blocked_path: Option<String>,
    pub(in crate::sdk) options: Vec<PermissionChoice>,
    pub(in crate::sdk) plan_exit: bool,
    pub(in crate::sdk) user_input: Option<UserInputRequest>,
    pub(in crate::sdk) elicitation_title: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::sdk) enum ChildOutcome {
    Completed,
    Failed,
    Stopped,
}

impl ChildOutcome {
    pub(in crate::sdk) fn settled(status: Option<&str>) -> Self {
        match status {
            Some("completed") => Self::Completed,
            Some("killed" | "stopped") => Self::Stopped,
            _ => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::sdk) enum BridgeChildEvent {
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
    Thought {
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
    ToolProgress {
        key: String,
        id: String,
        progress: String,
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
pub(in crate::sdk) struct BridgeToolFinish {
    pub(in crate::sdk) id: String,
    pub(in crate::sdk) name: String,
    pub(in crate::sdk) failed: bool,
    pub(in crate::sdk) is_create: bool,
    pub(in crate::sdk) text: Option<String>,
    pub(in crate::sdk) exit_code: Option<i32>,
    pub(in crate::sdk) original_file: Option<String>,
    pub(in crate::sdk) images: Vec<sage_acp_protocol::intent::NormalizedPayload>,
    pub(in crate::sdk) web_sources: Vec<sage_acp_protocol::intent::WebSource>,
}

impl BridgeToolFinish {
    pub(in crate::sdk) fn empty(id: String, name: String, failed: bool) -> Self {
        Self {
            id,
            name,
            failed,
            is_create: false,
            text: None,
            exit_code: None,
            original_file: None,
            images: Vec::new(),
            web_sources: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::sdk) struct Withdrawal {
    pub wire_id: String,
    pub tool_goes_on: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::sdk) enum BridgeEvent {
    Initialized {
        settings: SessionSettings,
        commands: Vec<sage_acp_core::AvailableCommand>,
    },
    SessionReady {
        commands: Vec<sage_acp_core::AvailableCommand>,
    },
    CommandsUpdated(Vec<sage_acp_core::AvailableCommand>),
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
        estimated_tokens: Option<u32>,
    },
    CompactionNotice,
    Plan(Vec<NormalizedPlanEntry>),
    ToolStart {
        id: String,
        name: String,
        input: Value,
        display_title: Option<String>,
        asked_again: bool,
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
    ToolFinish(Box<BridgeToolFinish>),
    PermissionAsk(Box<PermissionAsk>),
    PermissionWithdrawn(Withdrawal),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::sdk) enum SteerState {
    Waiting,
    Read,
    Dropped,
}

#[derive(Debug, Default, PartialEq)]
pub(in crate::sdk) struct Inbound {
    pub(in crate::sdk) events: Vec<BridgeEvent>,
    pub(in crate::sdk) replies: Vec<Value>,
    pub(in crate::sdk) session: Vec<SessionScopedEvent>,
    pub(in crate::sdk) native: Option<sage_acp_core::NativeRpcReply>,
    pub(in crate::sdk) usage: Option<super::usage::UsageReply>,
    pub(in crate::sdk) children: Vec<BridgeChildEvent>,
    pub(in crate::sdk) steers: Vec<(String, SteerState)>,
    pub(in crate::sdk) started: bool,
}

impl Inbound {
    pub(super) fn withdrawn(&mut self, wire_id: String, tool_goes_on: bool) {
        self.events
            .push(BridgeEvent::PermissionWithdrawn(Withdrawal {
                wire_id,
                tool_goes_on,
            }));
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::sdk) enum Sent {
    Prompt,
    Control(String),
    Answer(String),
    Steer(String),
}
