use sage_acp_core::host::ActivityRole;
use sage_acp_protocol::{
    contract::{
        RequiredText, RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId,
        SageServerRequestId, SageTurnId,
    },
    intent::{ActivityProvenanceV1, ExternalId, NormalizedPayload},
    lifecycle::{
        ActivityLifecycle, ItemLifecycle, ServerRequestState, ToolState, TurnState,
        TurnTerminalReason,
    },
    permissions::PermissionIntent,
};
use sage_acp_store::store::EncodedItemPayload;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DurableActivityItem {
    pub scope: TurnScope,
    pub external_activity_id: ExternalId,
    pub external_item_id: ExternalId,
    pub parent_external_activity_id: Option<ExternalId>,
    pub parent_external_item_id: ExternalId,
    pub activity_kind: RequiredText<128>,
    pub role: ActivityRole,
    pub activity_lifecycle: ActivityLifecycle,
    pub depth: u8,
    pub observed_sequence: u64,
    pub provenance: ActivityProvenanceV1,
    pub item_lifecycle: ItemLifecycle,
    pub item_tool_state: Option<ToolState>,
    pub payload: NormalizedPayload,
    pub payload_digest: String,
    pub now_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnScope {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
    pub turn_id: SageTurnId,
    pub binding_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionScope {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
    pub binding_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DurableAdapterEvent {
    Turn {
        scope: TurnScope,
        state: TurnState,
        native_turn_id: Option<ExternalId>,
        now_millis: i64,
    },
    Item {
        scope: TurnScope,
        external_item_id: ExternalId,
        lifecycle: ItemLifecycle,
        tool_state: Option<ToolState>,
        payload: NormalizedPayload,
        payload_digest: String,
        encoded_payload: Option<EncodedItemPayload>,
        now_millis: i64,
    },
    ChildThreadItem {
        scope: TurnScope,
        external_item_id: ExternalId,
        lifecycle: ItemLifecycle,
        payload: NormalizedPayload,
        payload_digest: String,
        child_thread_id: ExternalId,
        now_millis: i64,
    },
    ChildLiveItem {
        scope: TurnScope,
        child_thread_id: ExternalId,
        child_turn_id: ExternalId,
        item_id: ExternalId,
        role: Option<sage_acp_protocol::codex_protocol::ChildTextRole>,
        lifecycle: ItemLifecycle,
        tool_state: Option<ToolState>,
        payload: NormalizedPayload,
        payload_digest: String,
        now_millis: i64,
    },
    ChildTurnStatus {
        scope: TurnScope,
        child_thread_id: ExternalId,
        child_turn_id: ExternalId,
        status: TurnState,
        now_millis: i64,
    },
    FilePair {
        scope: TurnScope,
        external_item_id: ExternalId,
        old_text: String,
        new_text: String,
        now_millis: i64,
    },
    ActivityItem(Box<DurableActivityItem>),
    AgentWrite {
        scope: TurnScope,
        resource: sage_acp_protocol::intent::SafeResourceRef,
        digest: Option<[u8; 32]>,
        now_millis: i64,
    },
    PermissionRequest {
        intent: PermissionIntent,
        now_millis: i64,
    },
    PermissionResolved {
        scope: TurnScope,
        request_id: SageServerRequestId,
        state: ServerRequestState,
        now_millis: i64,
    },
    RuntimePayload {
        scope: TurnScope,
        external_item_id: ExternalId,
        payload: NormalizedPayload,
        payload_digest: String,
        now_millis: i64,
    },
    UsageSnapshot {
        scope: TurnScope,
        input_tokens: u64,
        output_tokens: u64,
        context_window: Option<u32>,
        now_millis: i64,
    },
    TurnSpend {
        scope: TurnScope,
        input_tokens: u64,
        output_tokens: u64,
        cache_read_tokens: u64,
        cache_write_tokens: u64,
        cost_micros: Option<u64>,
        model_id: Option<String>,
        provider_id: Option<String>,
        now_millis: i64,
    },
    TerminalReason {
        scope: TurnScope,
        reason: TurnTerminalReason,
        message: Option<String>,
        remediation: Option<String>,
        resets_at_ms: Option<i64>,
        now_millis: i64,
    },
    Session {
        scope: SessionScope,
        event: sage_acp_protocol::intent::session_event::SessionScopedEvent,
        now_millis: i64,
    },
}
