use sage_core::{error::AppError, text_enum};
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

text_enum! {
    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum WorkspaceMode {
        ReadOnly => "readOnly",
        Shared => "shared",
        Worktree => "worktree",
    }
}

text_enum! {
    #[derive(Default, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum SubthreadState {
        Queued => "queued",
        Starting => "starting",
        Running => "running",
        Waiting => "waiting",
        Completed => "completed",
        #[default]
        Failed => "failed",
        Cancelled => "cancelled",
        TimedOut => "timedOut",
        Orphaned => "orphaned",
    }
}

impl SubthreadState {
    pub fn is_settled(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Cancelled | Self::TimedOut | Self::Orphaned
        )
    }
}

text_enum! {
    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum WaitReason {
        Approval => "approval",
        Input => "input",
        SpawnApproval => "spawnApproval",
    }
}

text_enum! {
    #[derive(Default, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum WakeMode {
        #[default]
        Always => "always",
        Never => "never",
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
    pub(crate) fn of(child: &DelegatedSubthreadSummary) -> Self {
        let settled = child.settle_generation;
        if child.state == SubthreadState::Orphaned {
            Self::Abandoned
        } else if settled <= 0 || child.wake_mode == WakeMode::Never {
            Self::None
        } else if child.acked_generation >= settled {
            Self::Acknowledged
        } else if child.notified_generation >= settled {
            Self::Notified
        } else {
            Self::Pending
        }
    }
}

text_enum! {
    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum WakeDeliveryMode {
        StartedTurn => "startedTurn",
        Steered => "steered",
        Deferred => "deferred",
        Capped => "capped",
    }
}

text_enum! {
    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum WakeRecordState {
        Offered => "offered",
        Accepted => "accepted",
        Lost => "lost",
    }
}

text_enum! {
    pub enum DelegationToolKind {
        Spawn => "spawn",
        Send => "send",
        Cancel => "cancel",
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
