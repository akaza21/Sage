use super::profile::StandardAcpProfile;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionUpdateKind {
    UserMessageChunk,
    AgentMessageChunk,
    AgentThoughtChunk,
    ToolCall,
    ToolCallUpdate,
    Plan,
    UsageUpdate,
    AvailableCommandsUpdate,
    CurrentModeUpdate,
    ConfigOptionUpdate,
    SessionInfoUpdate,
    AsyncTaskSpawned,
    AsyncTaskProgress,
    AsyncTaskStateUpdate,
    SubagentSpawned,
    SubagentStateUpdate,
}

pub(crate) const SESSION_UPDATE_KINDS: &[SessionUpdateKind] = &[
    SessionUpdateKind::UserMessageChunk,
    SessionUpdateKind::AgentMessageChunk,
    SessionUpdateKind::AgentThoughtChunk,
    SessionUpdateKind::ToolCall,
    SessionUpdateKind::ToolCallUpdate,
    SessionUpdateKind::Plan,
    SessionUpdateKind::UsageUpdate,
    SessionUpdateKind::AvailableCommandsUpdate,
    SessionUpdateKind::CurrentModeUpdate,
    SessionUpdateKind::ConfigOptionUpdate,
    SessionUpdateKind::SessionInfoUpdate,
    SessionUpdateKind::AsyncTaskSpawned,
    SessionUpdateKind::AsyncTaskProgress,
    SessionUpdateKind::AsyncTaskStateUpdate,
    SessionUpdateKind::SubagentSpawned,
    SessionUpdateKind::SubagentStateUpdate,
];

impl SessionUpdateKind {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        SESSION_UPDATE_KINDS
            .iter()
            .copied()
            .find(|kind| kind.as_wire() == value)
    }

    pub(crate) fn as_wire(self) -> &'static str {
        match self {
            Self::UserMessageChunk => "user_message_chunk",
            Self::AgentMessageChunk => "agent_message_chunk",
            Self::AgentThoughtChunk => "agent_thought_chunk",
            Self::ToolCall => "tool_call",
            Self::ToolCallUpdate => "tool_call_update",
            Self::Plan => "plan",
            Self::UsageUpdate => "usage_update",
            Self::AvailableCommandsUpdate => "available_commands_update",
            Self::CurrentModeUpdate => "current_mode_update",
            Self::ConfigOptionUpdate => "config_option_update",
            Self::SessionInfoUpdate => "session_info_update",
            Self::AsyncTaskSpawned => "async_task_spawned",
            Self::AsyncTaskProgress => "async_task_progress",
            Self::AsyncTaskStateUpdate => "async_task_state_update",
            Self::SubagentSpawned => "subagent_spawned",
            Self::SubagentStateUpdate => "subagent_state_update",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolCallContentKind {
    Content,
    Diff,
    Terminal,
}

pub(crate) const TOOL_CALL_CONTENT_KINDS: &[ToolCallContentKind] = &[
    ToolCallContentKind::Content,
    ToolCallContentKind::Diff,
    ToolCallContentKind::Terminal,
];

impl ToolCallContentKind {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        TOOL_CALL_CONTENT_KINDS
            .iter()
            .copied()
            .find(|kind| kind.as_wire() == value)
    }

    pub(crate) fn as_wire(self) -> &'static str {
        match self {
            Self::Content => "content",
            Self::Diff => "diff",
            Self::Terminal => "terminal",
        }
    }
}

pub(crate) const UNKNOWN_UPDATE_REASON: &str = "The harness sent a session update this profile does not describe; \
its raw kind is retained and nothing is inferred from it";

pub(crate) const UNKNOWN_NOTIFICATION_REASON: &str = "The harness sent a notification outside the ACP method set; \
its raw method is retained and nothing is inferred from it";

pub(crate) const HARNESS_RPC_ERROR_CODE: &str = "harness_rpc_error";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnmappedUpdate {
    Absorbed,
    Surfaced(&'static str),
}

const STANDARD_UNMAPPED_UPDATES: &[(&str, UnmappedUpdate)] = &[
    ("user_message_chunk", UnmappedUpdate::Absorbed),
    ("available_commands_update", UnmappedUpdate::Absorbed),
    ("session_info_update", UnmappedUpdate::Absorbed),
    ("current_mode_update", UnmappedUpdate::Absorbed),
    ("config_option_update", UnmappedUpdate::Absorbed),
];

pub(crate) fn unmapped_update(profile: &StandardAcpProfile, kind: &str) -> UnmappedUpdate {
    profile
        .vendor_updates
        .iter()
        .chain(STANDARD_UNMAPPED_UPDATES)
        .find(|(name, _)| *name == kind)
        .map(|(_, disposition)| *disposition)
        .unwrap_or(UnmappedUpdate::Surfaced(UNKNOWN_UPDATE_REASON))
}
