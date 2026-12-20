use std::fmt;

use sage_domain::harness::HarnessBrand;
use sage_workbench_store::{
    DeliveryState, SubthreadAnswer, SubthreadEventSummary, SubthreadState, WaitReason,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const AGENTS_PROTOCOL_VERSION: &str = "sage-agents/2";
pub(crate) const MAX_PROMPT_BYTES: usize = 16_384;
pub(crate) const MAX_TITLE_CHARS: usize = 120;
pub(crate) const MAX_CLIENT_REQUEST_ID_LEN: usize = 128;
pub const SPAWN_NEXT_GUIDANCE: &str = "Completion wakes this chat. Do not call sage_wait_subthread unless this turn needs the result now; never poll.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelegationErrorCode {
    InvalidArguments,
    UnknownTool,
    ParentNotActive,
    NotFound,
    HarnessNotAdmitted,
    ModelUnavailable,
    CapDepth,
    CapActiveParent,
    CapActiveGlobal,
    CapLifetime,
    CapLiveTrees,
    WriterBusy,
    WorktreeUnavailable,
    SpawnDeclined,
    RequestIdConflict,
    QueueFull,
    CursorExpired,
    Terminal,
    Internal,
}

impl DelegationErrorCode {
    pub fn retryable(self) -> bool {
        matches!(
            self,
            Self::CapActiveParent
                | Self::CapActiveGlobal
                | Self::CapLiveTrees
                | Self::WriterBusy
                | Self::QueueFull
                | Self::Internal
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegationError {
    pub code: DelegationErrorCode,
    pub message: String,
    pub retryable: bool,
    pub retry_after_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl DelegationError {
    pub fn new(code: DelegationErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            retryable: code.retryable(),
            retry_after_ms: None,
            details: None,
        }
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    pub fn with_retry_after(mut self, retry_after_ms: u64) -> Self {
        self.retry_after_ms = Some(retry_after_ms);
        self
    }

    pub fn invalid_arguments(message: impl Into<String>) -> Self {
        Self::new(DelegationErrorCode::InvalidArguments, message)
    }
}

impl fmt::Display for DelegationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DelegationError {}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EmptyArgs {}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpawnArgs {
    #[serde(default)]
    pub client_request_id: Option<String>,
    pub title: String,
    pub prompt: String,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub harness_id: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub access_mode: Option<String>,
    #[serde(default)]
    pub workspace_mode: Option<String>,
    #[serde(default)]
    pub wake: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WaitArgs {
    #[serde(default)]
    pub subthread_ids: Option<Vec<String>>,
    #[serde(default)]
    pub wait_for: Option<String>,
    #[serde(default)]
    pub until: Option<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadArgs {
    pub subthread_id: String,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub max_bytes: Option<usize>,
    #[serde(default)]
    pub include: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageArgs {
    #[serde(default)]
    pub client_request_id: Option<String>,
    pub subthread_id: String,
    pub prompt: String,
    #[serde(default)]
    pub delivery: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelArgs {
    #[serde(default)]
    pub client_request_id: Option<String>,
    pub subthread_id: String,
    #[serde(default)]
    pub cascade: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListSubthreadsArgs {
    #[serde(default)]
    pub filter: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubthreadIdentityView {
    pub harness_id: Option<String>,
    pub brand: Option<HarnessBrand>,
    pub model_id: Option<String>,
    pub model_display_name: Option<String>,
    pub effort: Option<String>,
    pub identity_source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubthreadDeliveryView {
    pub state: DeliveryState,
    pub notified_generation: i64,
    pub acknowledged_generation: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubthreadView {
    pub subthread_id: String,
    pub parent_chat_id: String,
    pub root_chat_id: String,
    pub depth: i64,
    pub title: String,
    pub role: String,
    pub origin: String,
    pub identity: SubthreadIdentityView,
    pub access_mode: String,
    pub workspace_mode: String,
    pub state: SubthreadState,
    pub state_reason: Option<String>,
    pub wait_reason: Option<WaitReason>,
    pub stalled: bool,
    pub turn_count: i64,
    pub changed_files_count: i64,
    pub last_progress_at: Option<i64>,
    pub settle_generation: i64,
    pub delivery: SubthreadDeliveryView,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallerInfo {
    pub chat_id: String,
    pub depth: i64,
    pub harness_id: Option<String>,
    pub brand: Option<HarnessBrand>,
    pub model_id: Option<String>,
    pub access_mode: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegationLimitsView {
    pub max_depth: i64,
    pub max_active_per_parent: i64,
    pub max_active_global: i64,
    pub max_lifetime_per_parent: i64,
    pub active_for_caller: i64,
    pub active_global: i64,
    pub read_max_bytes: usize,
    pub wait_max_secs: u64,
    pub prompt_max_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessModelEntry {
    pub model_id: String,
    pub display_name: String,
    pub efforts: Vec<String>,
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessRuntimeCapabilities {
    pub active_turn_steer: bool,
    pub images: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessCapabilityEntry {
    pub harness_id: String,
    pub brand: Option<HarnessBrand>,
    pub display_name: String,
    pub status: String,
    pub default_model_id: Option<String>,
    pub models: Vec<HarnessModelEntry>,
    pub capabilities: HarnessRuntimeCapabilities,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilitiesResult {
    pub caller: CallerInfo,
    pub limits: DelegationLimitsView,
    pub access_modes: Vec<String>,
    pub workspace_modes: Vec<String>,
    pub harnesses: Vec<HarnessCapabilityEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpawnResult {
    pub replayed: bool,
    pub subthread: SubthreadView,
    pub next: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitResult {
    pub timed_out: bool,
    pub subthreads: Vec<SubthreadView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadReceiptView {
    pub acknowledged_generation: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadResult {
    pub subthread: SubthreadView,
    pub answer: Option<SubthreadAnswer>,
    pub events: Vec<SubthreadEventSummary>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
    pub changed_files: Vec<String>,
    pub artifacts: Vec<String>,
    pub provenance: String,
    pub receipt: ReadReceiptView,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryReceipt {
    pub receipt_id: String,
    pub mode: String,
    pub queue_position: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageResult {
    pub replayed: bool,
    pub subthread: SubthreadView,
    pub receipt: DeliveryReceipt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelResult {
    pub replayed: bool,
    pub already_settled: bool,
    pub cancelled: Vec<String>,
    pub subthread: SubthreadView,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListSubthreadsResult {
    pub subthreads: Vec<SubthreadView>,
}
