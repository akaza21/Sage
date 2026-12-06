use serde::{Deserialize, Serialize};

use super::attached_context::AttachedContexts;
use crate::acp::transcript_quote::Prompt;
use sage_acp_protocol::{
    contract::*,
    intent::{BindingId, EffortId, ModelId, PageCursor},
    lifecycle::TurnState,
};
pub use sage_binding_codex::CodexDiscoveryModel;

mod intent_validation;

pub use intent_validation::{
    IntentError, IntentSnapshot, validate_base_intent, validate_cancel_intent,
    validate_session_intent, validate_steer_intent,
};

pub use super::projection::AcpChatPage;
#[cfg(test)]
pub(crate) use super::runtime::notice_routes::MAX_PROJECTION_NOTICE_ROUTES;
pub(crate) use super::runtime::notice_routes::{ProjectionNoticeRoutes, route_projection_notice};

pub(crate) const ACP_PROJECTION_CHANGED_EVENT: &str = "acp-projection-changed-v1";
pub(crate) const ACP_PROJECTION_DELTA_EVENT: &str = "acp-projection-delta-v1";
pub(crate) const ACP_CHILD_PROJECTION_CHANGED_EVENT: &str = "acp-child-projection-changed-v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChildProjectionChangedV1 {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub child_projection_epoch: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GetAcpChatPageRequest {
    pub project_id: SageProjectId,
    pub project_generation: ProjectGeneration,
    pub chat_id: SageChatId,
    pub cursor: Option<PageCursor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_history_for: Option<SageChatId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GetAcpFileSnapshotRequest {
    pub project_id: SageProjectId,
    pub project_generation: ProjectGeneration,
    pub expected_projection_revision: ProjectionRevision,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
    pub turn_id: SageTurnId,
    pub item_id: SageItemId,
    pub diff_ordinal: u64,
    #[serde(with = "sage_acp_protocol::file_diff::wire_counter")]
    pub snapshot_revision: u64,
    pub root_id: SageRootId,
    pub relative_path: String,
    pub content_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpFileSnapshotResponse {
    pub project_id: SageProjectId,
    pub projection_revision: ProjectionRevision,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
    pub turn_id: SageTurnId,
    pub item_id: SageItemId,
    pub diff_ordinal: u64,
    pub root_id: SageRootId,
    pub relative_path: String,
    #[serde(with = "sage_acp_protocol::file_diff::wire_counter")]
    pub snapshot_revision: u64,
    pub old_text: String,
    pub new_text: String,
    pub old_bytes: u64,
    pub new_bytes: u64,
    pub content_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GetCodexDiscoveryRequest {
    #[serde(default)]
    pub refresh: bool,
    pub project_id: SageProjectId,
    pub project_generation: ProjectGeneration,
    pub binding_id: BindingId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CodexDiscoveryAccount {
    ManagedChatgpt,
    ApiKey,
    ProviderManaged,
    SignedOut,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodexDiscoveryResponse {
    pub project_id: SageProjectId,
    pub project_generation: ProjectGeneration,
    pub root_id: SageRootId,
    pub binding_id: BindingId,
    pub runtime_epoch: RuntimeEpoch,
    pub account: CodexDiscoveryAccount,
    pub account_read_started_at: i64,
    pub models: Vec<CodexDiscoveryModel>,
    pub default_model_id: Option<ModelId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodexAuthScope {
    pub project_id: SageProjectId,
    pub project_generation: ProjectGeneration,
    pub binding_id: BindingId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CodexAuthPhase {
    SignedOut,
    Waiting,
    Recovery,
    SignedIn,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodexAuthResponse {
    pub project_id: SageProjectId,
    pub project_generation: ProjectGeneration,
    pub binding_id: BindingId,
    pub phase: CodexAuthPhase,
    pub revision: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartAcpSessionRequest {
    pub project_id: SageProjectId,
    pub project_generation: ProjectGeneration,
    pub chat_id: SageChatId,
    pub expected_projection_revision: ProjectionRevision,
    pub client_intent_id: ClientIntentId,
    pub binding_id: BindingId,
    pub model_id: Option<ModelId>,
    #[serde(default)]
    pub effort: Option<EffortId>,
    #[serde(default)]
    pub replace_head: bool,
    #[serde(default = "default_carry_context")]
    pub carry_context: bool,
}

fn default_carry_context() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivateAcpSessionRequest {
    pub project_id: SageProjectId,
    pub project_generation: ProjectGeneration,
    pub chat_id: SageChatId,
    pub expected_projection_revision: ProjectionRevision,
    pub client_intent_id: ClientIntentId,
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum StagedSelection {
    Revision(String),
    RetryOf(SageTurnId),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "target",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SendAcpTurnRequest {
    Session {
        project_id: SageProjectId,
        project_generation: ProjectGeneration,
        chat_id: SageChatId,
        expected_projection_revision: ProjectionRevision,
        client_intent_id: ClientIntentId,
        session_id: SageAgentSessionId,
        runtime_epoch: RuntimeEpoch,
        prompt: Prompt,
        #[serde(default)]
        attached_context: AttachedContexts,
        #[serde(default)]
        staged: Option<StagedSelection>,
    },
    NewSession {
        project_id: SageProjectId,
        project_generation: ProjectGeneration,
        chat_id: SageChatId,
        expected_projection_revision: ProjectionRevision,
        client_intent_id: ClientIntentId,
        binding_id: BindingId,
        model_id: Option<ModelId>,
        prompt: Prompt,
        #[serde(default)]
        attached_context: AttachedContexts,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelAcpTurnRequest {
    pub project_id: SageProjectId,
    pub project_generation: ProjectGeneration,
    pub chat_id: SageChatId,
    pub expected_projection_revision: ProjectionRevision,
    pub client_intent_id: ClientIntentId,
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
    pub turn_id: SageTurnId,
    pub expected_turn_state: TurnState,
    pub expected_turn_revision: EntityRevision,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SteerAcpTurnRequest {
    pub project_id: SageProjectId,
    pub project_generation: ProjectGeneration,
    pub chat_id: SageChatId,
    pub expected_projection_revision: ProjectionRevision,
    pub client_intent_id: ClientIntentId,
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
    pub turn_id: SageTurnId,
    pub expected_turn_revision: EntityRevision,
    pub prompt: Prompt,
    #[serde(default)]
    pub attached_context: AttachedContexts,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloseAcpSessionRequest {
    pub project_id: SageProjectId,
    pub project_generation: ProjectGeneration,
    pub chat_id: SageChatId,
    pub expected_projection_revision: ProjectionRevision,
    pub client_intent_id: ClientIntentId,
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpMutationResponse {
    pub projection: AcpChatPage,
}

pub use crate::acp::store::projection_delta::ProjectionChangedV1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AcpUnavailableReason {
    DesktopRuntimeUnavailable,
    BindingUnavailable,
    CapabilityUnavailable,
    PlatformUnsupported,
    SessionUnavailable,
    ImageInputUnsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AcpConflictResource {
    ConfigRevision,
    ProjectGeneration,
    ProjectionRevision,
    Session,
    RuntimeEpoch,
    TurnState,
    TurnRevision,
    ClientIntent,
    SteerOutcomeUnknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AcpCapacityResource {
    ActiveTurn,
    LiveTree,
    History,
    PageRead,
    Storage,
    Queue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AcpIpcError {
    Unavailable {
        reason: AcpUnavailableReason,
        message: SafeText<8192>,
    },
    Conflict {
        resource: AcpConflictResource,
        message: SafeText<8192>,
    },
    Capacity {
        resource: AcpCapacityResource,
        limit: u64,
        message: SafeText<8192>,
    },
    InvalidRequest {
        message: SafeText<8192>,
    },
    Rejected {
        message: SafeText<8192>,
    },
    SignInRequired {
        message: SafeText<8192>,
        #[serde(skip_serializing_if = "Option::is_none")]
        terminal_at: Option<i64>,
    },
    RecoveryRequired {
        message: SafeText<8192>,
    },
    Internal {
        message: SafeText<8192>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PromptDispatch {
    NotStarted,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendAcpTurnFailure {
    #[serde(flatten)]
    pub failure: AcpIpcError,
    pub prompt_dispatch: PromptDispatch,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountReadFailure {
    #[serde(flatten)]
    pub failure: AcpIpcError,
    pub account_read_started_at: i64,
}
