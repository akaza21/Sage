use sage_core::error::AppError;
use serde::{Deserialize, Serialize};

pub(crate) mod lifecycle;
pub(crate) mod reconcile;
pub(crate) mod requests;
pub(crate) mod store;
pub(crate) mod store_queries;
pub(crate) mod store_read;
pub(crate) mod wake_attach;
pub(crate) mod wakes;

pub const MAX_DELEGATION_DEPTH: i64 = 1;
pub const MAX_ACTIVE_CHILDREN_PER_PARENT: i64 = 3;
pub const MAX_ACTIVE_DELEGATED_GLOBAL: i64 = 4;
pub const MAX_SUBTHREADS_PER_PARENT: i64 = 32;
pub const MAX_READ_OUTPUT_BYTES: usize = 32_768;
pub(crate) const MAX_REQUESTS_PER_PARENT: i64 = 256;
pub(crate) const MAX_WAKES_PER_ROOT_ROWS: i64 = 64;
pub const MAX_WAKES_PER_ROOT_LIFETIME: i64 = 50;
pub(crate) const REQUEST_RETENTION_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceMode {
    ReadOnly,
    Shared,
    Worktree,
}

impl WorkspaceMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "readOnly" => Some(Self::ReadOnly),
            "shared" => Some(Self::Shared),
            "worktree" => Some(Self::Worktree),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "readOnly",
            Self::Shared => "shared",
            Self::Worktree => "worktree",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubthreadState {
    Queued,
    Starting,
    Running,
    Waiting,
    Completed,
    Failed,
    Cancelled,
    TimedOut,
    Orphaned,
}

impl SubthreadState {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "queued" => Some(Self::Queued),
            "starting" => Some(Self::Starting),
            "running" => Some(Self::Running),
            "waiting" => Some(Self::Waiting),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            "timedOut" => Some(Self::TimedOut),
            "orphaned" => Some(Self::Orphaned),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timedOut",
            Self::Orphaned => "orphaned",
        }
    }

    pub fn is_settled(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Cancelled | Self::TimedOut | Self::Orphaned
        )
    }

    pub fn is_active(self) -> bool {
        !self.is_settled()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WaitReason {
    Approval,
    Input,
    SpawnApproval,
}

impl WaitReason {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "approval" => Some(Self::Approval),
            "input" => Some(Self::Input),
            "spawnApproval" => Some(Self::SpawnApproval),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approval => "approval",
            Self::Input => "input",
            Self::SpawnApproval => "spawnApproval",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WakeMode {
    Always,
    Never,
}

impl WakeMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "always" => Some(Self::Always),
            "never" => Some(Self::Never),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Always => "always",
            Self::Never => "never",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryState {
    None,
    Pending,
    Notified,
    Acknowledged,
    Abandoned,
}

impl DeliveryState {
    pub fn derive(
        state: SubthreadState,
        wake_mode: WakeMode,
        settle_generation: i64,
        notified_generation: i64,
        acked_generation: i64,
    ) -> Self {
        if state == SubthreadState::Orphaned {
            return Self::Abandoned;
        }
        if settle_generation <= 0 || wake_mode == WakeMode::Never {
            return Self::None;
        }
        if acked_generation >= settle_generation {
            Self::Acknowledged
        } else if notified_generation >= settle_generation {
            Self::Notified
        } else {
            Self::Pending
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WakeDeliveryMode {
    StartedTurn,
    Steered,
    Deferred,
    Capped,
}

impl WakeDeliveryMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StartedTurn => "startedTurn",
            Self::Steered => "steered",
            Self::Deferred => "deferred",
            Self::Capped => "capped",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WakeRecordState {
    Offered,
    Accepted,
    Lost,
}

impl WakeRecordState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Offered => "offered",
            Self::Accepted => "accepted",
            Self::Lost => "lost",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelegationToolKind {
    Spawn,
    Send,
    Cancel,
}

impl DelegationToolKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Spawn => "spawn",
            Self::Send => "send",
            Self::Cancel => "cancel",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DelegationStoreError {
    #[error("Parent Chat does not exist")]
    ParentNotFound,
    #[error("Sub-agent not found")]
    NotFound,
    #[error("Delegated sub-agents are bounded to depth {limit}.")]
    CapDepth { limit: i64 },
    #[error("At most {limit} sub-agents may run at once in this chat.")]
    CapActiveParent { limit: i64, active: i64 },
    #[error("At most {limit} sub-agents may run at once across Sage.")]
    CapActiveGlobal { limit: i64, active: i64 },
    #[error("A chat may spawn at most {limit} sub-agents over its lifetime.")]
    CapLifetime { limit: i64, total: i64 },
    #[error("Only one active shared writer sub-agent may run per project at once.")]
    WriterBusy,
    #[error("Worktree workspace mode is unavailable.")]
    WorktreeUnavailable,
    #[error("Request id was already used with different arguments.")]
    RequestIdConflict,
    #[error("Read cursor expired past retention.")]
    CursorExpired { reset_cursor: String },
    #[error("{0}")]
    InvalidInput(String),
    #[error(transparent)]
    Storage(#[from] AppError),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegatedSubthreadSummary {
    pub child_chat_id: String,
    pub project_id: String,
    pub parent_chat_id: String,
    pub root_chat_id: String,
    pub title: String,
    pub role: String,
    pub depth: i64,
    pub binding_id: Option<String>,
    pub model_id: Option<String>,
    pub requested_effort: Option<String>,
    pub identity_from_session: bool,
    pub access_mode: String,
    pub workspace_mode: String,
    pub state: SubthreadState,
    pub state_reason: Option<String>,
    pub wait_reason: Option<WaitReason>,
    pub wake_mode: WakeMode,
    pub turn_count: i64,
    pub changed_files_count: i64,
    pub last_progress_at: Option<i64>,
    pub settle_generation: i64,
    pub notified_generation: i64,
    pub acked_generation: i64,
    pub delivery_state: DeliveryState,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubthreadAnswer {
    pub turn_id: String,
    pub generation: i64,
    pub text: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubthreadEventSummary {
    pub seq: String,
    pub kind: String,
    pub at: i64,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegatedSubthreadRead {
    pub summary: DelegatedSubthreadSummary,
    pub answer: Option<SubthreadAnswer>,
    pub events: Vec<SubthreadEventSummary>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
    pub changed_files: Vec<String>,
    pub artifacts: Vec<String>,
    pub acknowledged_generation: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatTurnSnapshot {
    pub latest_turn_id: Option<String>,
    pub latest_turn_state: Option<String>,
    pub latest_terminal_reason: Option<String>,
    pub has_pending_approval: bool,
    pub queue_non_empty: bool,
    pub session_binding_id: Option<String>,
    pub session_model_id: Option<String>,
    pub active_turn_steer: bool,
}
