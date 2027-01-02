use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageServerRequestId, SageTurnId,
};
use sage_acp_protocol::intent::user_input::UserInputAnswers;
use sage_acp_protocol::lifecycle::{TurnState, TurnTerminalReason};
use sage_domain::{
    harness::HarnessDefinition, project::BootstrapSnapshot, repository::ProjectRepositoryStatus,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    event::HostBrowserScope,
    id::{HostInstanceId, RemoteArch, RemoteOsKind, RemoteServerKind},
};

pub use crate::rpc_fs_git::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireTurnStatus {
    pub state: TurnState,
    pub updated_at: i64,
    pub created_at: i64,
    pub terminal_at: Option<i64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sign_in: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted_on_close: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_reason: Option<TurnTerminalReason>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireThreadMember {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub title: String,
    pub thread_id: String,
    pub parent_chat_id: Option<String>,
    pub subagent: bool,
    pub created_at: i64,
    pub lifecycle: Option<String>,
    pub wait_reason: Option<String>,
    pub latest_turn: Option<WireTurnStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum WirePermissionDecision {
    Ask,
    AllowOnce,
    AllowAlways { scope_id: Option<String> },
    Deny { reason: Option<String> },
    Answer { answers: UserInputAnswers },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WireBrowserPermissionChoice {
    AllowOnce,
    AllowForOriginSession,
    AllowDeveloperMode,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostBrowserFailure {
    InvalidRequest,
    Capacity,
    StaleHandle,
    Unavailable,
    OutcomeUnknown,
    Denied,
    NoAttachment,
    UserControl,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostBrowserSnapshotNode {
    pub handle: String,
    pub role: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostBrowserConsoleEntry {
    pub cursor: u64,
    pub level: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostBrowserNetworkEntry {
    pub cursor: u64,
    pub method: String,
    pub url: String,
    pub status: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum HostBrowserResultData {
    OpenTab {
        #[serde(rename = "tabId")]
        tab_id: u64,
    },
    Navigate {
        url: String,
        navigation_epoch: u64,
    },
    SnapshotPage {
        navigation_epoch: u64,
        text: String,
        nodes: Vec<HostBrowserSnapshotNode>,
    },
    Act {
        applied: bool,
    },
    WaitFor {
        matched: bool,
    },
    Screenshot {
        width: u32,
        height: u32,
        jpeg_base64: String,
    },
    ReadConsole {
        next_cursor: u64,
        entries: Vec<HostBrowserConsoleEntry>,
    },
    ReadNetwork {
        next_cursor: u64,
        entries: Vec<HostBrowserNetworkEntry>,
    },
    Cdp {
        result: serde_json::Value,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostBrowserResult {
    pub scope: HostBrowserScope,
    pub result: HostBrowserResultData,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteBrowserTabState {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub tab_id: u64,
    pub tab_label: String,
    pub url: String,
    pub tab_revision: u64,
    pub user_control: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_client_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum BrowserTabSyncEvent {
    Attach {
        state: RemoteBrowserTabState,
    },
    Detach {
        tab_id: u64,
        tab_label: String,
    },
    TakeOver {
        tab_label: String,
    },
    HandBack {
        tab_label: String,
    },
    Closed {
        tab_label: String,
    },
    Navigated {
        tab_id: u64,
        url: String,
        tab_revision: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOpenRequest {
    pub request_id: SageServerRequestId,
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub turn_id: SageTurnId,
    pub runtime_epoch: RuntimeEpoch,
    pub thread_chat_id: SageChatId,
    pub thread_title: String,
    pub binding_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_ttl_ms: Option<u64>,
    pub item_json: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteChatPage {
    pub project_id: String,
    pub chat_id: String,
    pub page_json: serde_json::Value,
    #[serde(default)]
    pub access_mode: Option<SessionAccessMode>,
    #[serde(default)]
    pub access_binding_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResyncSnapshot {
    pub bootstrap: BootstrapSnapshot,
    pub open_requests: Vec<RemoteOpenRequest>,
    pub visible_pages: Vec<RemoteChatPage>,
    pub harnesses: Vec<HarnessDefinition>,
    pub repo_state: Option<ProjectRepositoryStatus>,
    pub active_browser_tabs: Vec<RemoteBrowserTabState>,
    pub event_log_id: Uuid,
    pub event_seq: u64,
}

impl PartialEq for ResyncSnapshot {
    fn eq(&self, other: &Self) -> bool {
        serde_json::to_value(self).ok() == serde_json::to_value(other).ok()
    }
}

impl Eq for ResyncSnapshot {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireSlashCommandEntry {
    pub name: String,
    pub description: String,
    pub hint: Option<String>,
    pub source_label: Option<String>,
    pub is_sage_builtin: bool,
    pub is_action: bool,
    pub native_control: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStatusResponse {
    pub host_id: HostInstanceId,
    pub host_name: String,
    pub os: RemoteOsKind,
    pub arch: RemoteArch,
    pub host_version: String,
    pub daemon_pid: u32,
    pub server_kind: RemoteServerKind,
    pub connected_clients: u32,
    pub active_turns: u32,
    pub active_ptys: u32,
    pub uptime_secs: u64,
    pub idle_exit_secs: u64,
    #[serde(default)]
    pub memory_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_sample_age_ms: Option<u64>,
}
