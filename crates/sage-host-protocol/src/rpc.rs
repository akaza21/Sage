use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{
        ClientIntentId, RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId,
        SageServerRequestId, SageTurnId,
    },
    intent::PageCursor,
};
use sage_domain::{
    harness::{HarnessDefinition, ModelOption},
    project::{BootstrapSnapshot, ProjectSummary},
};
use serde::{Deserialize, Serialize};

pub use crate::rpc_ops::*;
pub use crate::rpc_project::*;
pub use crate::rpc_repository::*;
pub use crate::rpc_session::*;
use crate::{event::ListeningPort, id::RemotePath, json_patch::JsonPatch};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "code", rename_all = "camelCase")]
pub enum HostRpcError {
    #[error("{message}")]
    InvalidRequest { message: String },
    #[error("not found: {message}")]
    NotFound { message: String },
    #[error("permission denied: {message}")]
    PermissionDenied { message: String },
    #[error("conflict: {message}")]
    Conflict { message: String },
    #[error("capacity exceeded: {message}")]
    CapacityExceeded { message: String },
    #[error("unsupported operation: {message}")]
    Unsupported { message: String },
    #[error("operation timed out: {message}")]
    Timeout { message: String },
    #[error("host is busy: {message}")]
    HostBusy { message: String },
    #[error("protocol version mismatch: client={client_version}, host={host_version}")]
    VersionMismatch {
        client_version: u32,
        host_version: u32,
    },
    #[error("host disconnected: {message}")]
    Disconnected { message: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "camelCase")]
pub enum HostRequest {
    ReadChanges {
        read: Box<HostRequest>,
        since: Option<u64>,
    },
    Bootstrap,
    ResyncSnapshot {
        active_project_id: Option<String>,
        visible_chat_ids: Vec<String>,
    },
    LoadChatPage {
        project_id: String,
        chat_id: String,
        cursor: Option<PageCursor>,
    },
    LoadThreadMembers {
        project_id: String,
        thread_ids: Vec<String>,
    },
    SetMaxAccessMode {
        max_access_mode: Option<SessionAccessMode>,
    },
    CreateProject {
        folder: RemotePath,
    },
    SwitchProject {
        target_project_id: String,
    },
    AddProjectRoot {
        project_id: String,
        folder: RemotePath,
    },
    CreateChat {
        project_id: Option<String>,
        main_chat_id: Option<String>,
    },
    MoveChat {
        project_id: String,
        chat_id: String,
        target_project_id: String,
    },
    ArchiveChat {
        project_id: String,
        chat_id: String,
    },
    RestoreChat {
        project_id: String,
        chat_id: String,
    },
    RemoveProject {
        project_id: String,
    },
    DeleteChat {
        project_id: String,
        chat_id: String,
    },
    SendPrompt {
        client_intent_id: ClientIntentId,
        project_id: String,
        chat_id: String,
        binding_id: String,
        model_id: Option<String>,
        effort: Option<String>,
        access_mode: SessionAccessMode,
        prompt_text: String,
        #[serde(default)]
        staged_attachment_ids: Vec<String>,
    },
    SteerTurn {
        project_id: String,
        chat_id: String,
        session_id: String,
        turn_id: String,
        binding_id: String,
        queue_id: u64,
        prompt_text: String,
        #[serde(default)]
        staged_attachment_ids: Vec<String>,
        plans_under: Option<SessionAccessMode>,
    },
    CancelTurn {
        project_id: String,
        chat_id: String,
        session_id: Option<String>,
        turn_id: Option<String>,
        binding_id: Option<String>,
    },
    ForkChat {
        project_id: String,
        chat_id: String,
        through_turn_id: Option<String>,
    },
    RewindChat {
        project_id: String,
        chat_id: String,
        target_turn_id: String,
        #[serde(default)]
        restore_files: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
    },
    ListOpenRequests,
    ResolvePermission {
        project_id: SageProjectId,
        chat_id: SageChatId,
        session_id: SageAgentSessionId,
        turn_id: SageTurnId,
        runtime_epoch: RuntimeEpoch,
        request_id: SageServerRequestId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_revision: Option<u64>,
        decision: WirePermissionDecision,
    },
    ResolveBrowserPermission {
        project_id: SageProjectId,
        chat_id: SageChatId,
        session_id: SageAgentSessionId,
        turn_id: SageTurnId,
        runtime_epoch: RuntimeEpoch,
        request_id: SageServerRequestId,
        choice: WireBrowserPermissionChoice,
    },
    BrowserMcpReply {
        call_id: u64,
        outcome: Result<HostBrowserResult, HostBrowserFailure>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lease_sync: Option<RemoteBrowserTabState>,
    },
    BrowserTabSync {
        project_id: SageProjectId,
        chat_id: SageChatId,
        event: BrowserTabSyncEvent,
    },
    SetShownChats {
        chat_ids: Vec<String>,
    },
    ListDelegatedSubthreads {
        project_id: String,
        parent_chat_id: String,
    },
    ApproveSubthread {
        project_id: String,
        subthread_id: String,
        #[serde(default)]
        allow_for_chat: bool,
    },
    DeclineSubthread {
        project_id: String,
        subthread_id: String,
    },
    CancelSubthread {
        project_id: String,
        subthread_id: String,
    },
    ArtifactOp(ArtifactOpRequest),
    DiscoverHarnesses {
        refresh: bool,
    },
    ListModels {
        harness_id: String,
    },
    SlashCatalog {
        project_id: Option<String>,
        chat_id: Option<String>,
        session_id: Option<String>,
        runtime_epoch: Option<RuntimeEpoch>,
        harness_id: String,
    },
    ProbeQuota {
        harness_id: Option<String>,
    },
    WorkspaceOp(WorkspaceOpRequest),
    GitOp(GitOpRequest),
    TerminalOp(TerminalOpRequest),
    SessionOp(SessionOpRequest),
    ListDevPorts,
    OpenTunnel {
        target_host: String,
        target_port: u16,
    },
    CloseTunnel {
        tunnel_id: u64,
    },
    StagePromptAttachment {
        upload_id: String,
        chunk_index: u32,
        total_chunks: u32,
        media_type: String,
        #[serde(with = "crate::b64_bytes")]
        data: Vec<u8>,
    },
    HostStatus,
    GracefulStop {
        force: bool,
    },
}

impl PartialEq for HostRequest {
    fn eq(&self, other: &Self) -> bool {
        serde_json::to_value(self).ok() == serde_json::to_value(other).ok()
    }
}

impl Eq for HostRequest {}

pub const MAX_KEPT_READS: usize = 8;

impl HostRequest {
    pub fn is_repeated_read(&self) -> bool {
        matches!(
            self,
            Self::Bootstrap | Self::ResyncSnapshot { .. } | Self::LoadChatPage { cursor: None, .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedRead {
    pub version: u64,
    pub changes: JsonPatch,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "camelCase")]
pub enum HostResponse {
    Ack,
    ChangedSince(ChangedRead),
    Bootstrap(Box<BootstrapSnapshot>),
    ResyncSnapshot(Box<ResyncSnapshot>),
    ChatPage(RemoteChatPage),
    ThreadMembers(Vec<WireThreadMember>),
    ProjectSummary(ProjectSummary),
    ChatId {
        chat_id: String,
    },
    ChatIds {
        chat_ids: Vec<String>,
    },
    ProjectRemoved {
        deleted_chat_ids: Vec<String>,
        refusal: Option<String>,
    },
    TurnDispatched {
        client_intent_id: ClientIntentId,
        already_recorded: bool,
    },
    OpenRequests(Vec<RemoteOpenRequest>),
    PermissionResolved {
        request_id: SageServerRequestId,
        already_resolved: bool,
    },
    Subthreads {
        items_json: Vec<serde_json::Value>,
    },
    ArtifactOp(ArtifactOpResponse),
    Harnesses(Vec<HarnessDefinition>),
    Models(Vec<ModelOption>),
    SlashCatalog(Vec<WireSlashCommandEntry>),
    WorkspaceOp(WorkspaceOpResponse),
    GitOp(GitOpResponse),
    TerminalOp(TerminalOpResponse),
    SessionOp(SessionOpResponse),
    DevPorts(Vec<ListeningPort>),
    TunnelOpened {
        tunnel_id: u64,
    },
    AttachmentStaged {
        upload_id: String,
        complete: bool,
    },
    ChatRewound {
        summary: Option<String>,
        access_mode: Option<SessionAccessMode>,
        pictures: Vec<WireRewoundPicture>,
    },
    HostStatus(HostStatusResponse),
}

impl PartialEq for HostResponse {
    fn eq(&self, other: &Self) -> bool {
        serde_json::to_value(self).ok() == serde_json::to_value(other).ok()
    }
}

impl Eq for HostResponse {}
