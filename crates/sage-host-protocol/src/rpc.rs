use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{
        ClientIntentId, RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId,
        SageServerRequestId, SageTurnId,
    },
    intent::PageCursor,
};
use serde::{Deserialize, Serialize};

use crate::id::RemotePath;
pub use crate::rpc_ops::*;
pub use crate::rpc_project::*;
pub use crate::rpc_repository::*;
pub use crate::rpc_response::*;
pub use crate::rpc_session::*;
pub use crate::rpc_threads::*;
pub use crate::rpc_types::*;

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
    /// Targeted or keyset-paged remote thread summary read (`#1396`, `#1426`).
    ListThreads {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        only: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<WireThreadListCursor>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        archived: Option<bool>,
    },
    /// Cross-project batched thread member load enforcing total 128-root ceiling (`#1396`).
    LoadThreadMembersBatch {
        projects: Vec<ProjectThreadBatch>,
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
        match (self.repeated_read_key(), other.repeated_read_key()) {
            (Some(a), Some(b)) => a == b,
            (Some(_), None) | (None, Some(_)) => false,
            (None, None) => serde_json::to_value(self).ok() == serde_json::to_value(other).ok(),
        }
    }
}

impl Eq for HostRequest {}

impl HostRequest {
    pub fn is_repeated_read(&self) -> bool {
        matches!(
            self,
            Self::Bootstrap | Self::ResyncSnapshot { .. } | Self::LoadChatPage { cursor: None, .. }
        )
    }

    /// Returns a typed hashable cache key for repeatable reads without JSON serialization (`#1409`).
    pub fn repeated_read_key(&self) -> Option<RepeatedReadKey> {
        match self {
            Self::Bootstrap => Some(RepeatedReadKey::Bootstrap),
            Self::ResyncSnapshot {
                active_project_id,
                visible_chat_ids,
            } => Some(RepeatedReadKey::ResyncSnapshot {
                active_project_id: active_project_id.clone(),
                visible_chat_ids: visible_chat_ids.clone(),
            }),
            Self::LoadChatPage {
                project_id,
                chat_id,
                cursor: None,
            } => Some(RepeatedReadKey::LoadChatPageNewest {
                project_id: project_id.clone(),
                chat_id: chat_id.clone(),
            }),
            _ => None,
        }
    }

    /// Stable wire method name for telemetry and `#1384` route benchmarks, unwrapping `ReadChanges`.
    pub fn method_name(&self) -> &'static str {
        match self {
            Self::ReadChanges { read, .. } => read.method_name(),
            Self::Bootstrap => "bootstrap",
            Self::ResyncSnapshot { .. } => "resyncSnapshot",
            Self::LoadChatPage { .. } => "loadChatPage",
            Self::LoadThreadMembers { .. } => "loadThreadMembers",
            Self::ListThreads { .. } => "listThreads",
            Self::LoadThreadMembersBatch { .. } => "loadThreadMembersBatch",
            Self::SetMaxAccessMode { .. } => "setMaxAccessMode",
            Self::CreateProject { .. } => "createProject",
            Self::SwitchProject { .. } => "switchProject",
            Self::AddProjectRoot { .. } => "addProjectRoot",
            Self::CreateChat { .. } => "createChat",
            Self::MoveChat { .. } => "moveChat",
            Self::ArchiveChat { .. } => "archiveChat",
            Self::RestoreChat { .. } => "restoreChat",
            Self::RemoveProject { .. } => "removeProject",
            Self::DeleteChat { .. } => "deleteChat",
            Self::SendPrompt { .. } => "sendPrompt",
            Self::SteerTurn { .. } => "steerTurn",
            Self::CancelTurn { .. } => "cancelTurn",
            Self::ForkChat { .. } => "forkChat",
            Self::RewindChat { .. } => "rewindChat",
            Self::ListOpenRequests => "listOpenRequests",
            Self::ResolvePermission { .. } => "resolvePermission",
            Self::ResolveBrowserPermission { .. } => "resolveBrowserPermission",
            Self::BrowserMcpReply { .. } => "browserMcpReply",
            Self::BrowserTabSync { .. } => "browserTabSync",
            Self::SetShownChats { .. } => "setShownChats",
            Self::ListDelegatedSubthreads { .. } => "listDelegatedSubthreads",
            Self::ApproveSubthread { .. } => "approveSubthread",
            Self::DeclineSubthread { .. } => "declineSubthread",
            Self::CancelSubthread { .. } => "cancelSubthread",
            Self::ArtifactOp(op) => op.method_name(),
            Self::DiscoverHarnesses { .. } => "discoverHarnesses",
            Self::ListModels { .. } => "listModels",
            Self::SlashCatalog { .. } => "slashCatalog",
            Self::ProbeQuota { .. } => "probeQuota",
            Self::WorkspaceOp(op) => op.method_name(),
            Self::GitOp(op) => op.method_name(),
            Self::TerminalOp(op) => op.method_name(),
            Self::SessionOp(op) => op.method_name(),
            Self::ListDevPorts => "listDevPorts",
            Self::OpenTunnel { .. } => "openTunnel",
            Self::CloseTunnel { .. } => "closeTunnel",
            Self::StagePromptAttachment { .. } => "stagePromptAttachment",
            Self::HostStatus => "hostStatus",
            Self::GracefulStop { .. } => "gracefulStop",
        }
    }
}
