use std::fmt;

use sage_acp_protocol::contract::{
    RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId,
};
use sage_domain::harness::ModelOption;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::id::HostId;

pub use crate::event_stream::{ChatStreamDelta, ChatStreamDeltaKind, MAX_STREAM_DELTA_BYTES};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaWindowDto {
    pub label: Option<String>,
    pub window_minutes: i64,
    pub used_percent: f64,
    pub resets_at_ms: Option<i64>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessQuotaDto {
    pub harness_id: String,
    pub plan: Option<String>,
    pub limit_reached: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_credits: Option<f64>,
    pub updated_at_ms: i64,
    pub windows: Vec<QuotaWindowDto>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendTotalsDto {
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub total_tokens: i64,
    pub cost_usd: f64,
    pub turn_count: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSpendDto {
    pub provider_id: String,
    pub label: String,
    pub harnesses: Vec<String>,
    pub day: SpendTotalsDto,
    pub week: SpendTotalsDto,
    pub daily_usd_cap: Option<f64>,
    pub weekly_usd_cap: Option<f64>,
    pub last_recorded_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUsageSummaryDto {
    pub quotas: Vec<HarnessQuotaDto>,
    pub providers: Vec<ProviderSpendDto>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListeningPort {
    pub port: u16,
    pub addr: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserCommandOwner {
    pub client_id: String,
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub turn_id: SageTurnId,
    pub runtime_epoch: RuntimeEpoch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostBrowserScope {
    pub session_id: String,
    pub tab_id: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HostBrowserFillValue(String);

impl HostBrowserFillValue {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for HostBrowserFillValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HostBrowserFillValue([redacted])")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostViewportRegion {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum HostBrowserAction {
    Click {
        handle: String,
    },
    Fill {
        handle: String,
        value: HostBrowserFillValue,
    },
    Key {
        handle: String,
        key: String,
    },
    Scroll {
        handle: String,
        delta_x: i32,
        delta_y: i32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum HostWaitCondition {
    Handle { handle: String },
    Text { text: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum HostBrowserCommand {
    OpenTab {
        url: String,
    },
    Navigate {
        url: String,
    },
    SnapshotPage {},
    Act {
        action: HostBrowserAction,
    },
    WaitFor {
        condition: HostWaitCondition,
        timeout_ms: u32,
    },
    Screenshot {
        region: Option<HostViewportRegion>,
    },
    ReadConsole {
        cursor: Option<u64>,
        limit: usize,
    },
    ReadNetwork {
        cursor: Option<u64>,
        limit: usize,
    },
    Cdp {
        method: String,
        #[serde(default)]
        params: serde_json::Map<String, serde_json::Value>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostBrowserRequest {
    pub scope: HostBrowserScope,
    pub command: HostBrowserCommand,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum BrowserTabLifecycleAction {
    CloseTab { label: String },
    CloseTabForShutdown { label: String },
    QuarantineTab { label: String },
    ClearHighlight { label: String },
    EmitAgentControl { tab: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireUnsavedArtifact {
    pub tool_call_id: String,
    pub artifact_id: Option<String>,
    pub title: Option<String>,
    pub kind: Option<String>,
    pub language: Option<String>,
    pub content: String,
    pub open: bool,
    pub is_patch: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum WireArtifactChange {
    Writing { artifact: WireUnsavedArtifact },
    Saved { artifact_id: String, version: i64 },
    Refused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireArtifactsNotice {
    pub project_id: String,
    pub chat_id: String,
    pub change: WireArtifactChange,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WireSessionImportState {
    #[default]
    Idle,
    Running,
    Completed,
    Cancelled,
    StoppedAtHeadroom,
    Failed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireSessionImportProgress {
    pub job_id: String,
    pub state: WireSessionImportState,
    pub total_discovered: u32,
    pub imported: u32,
    pub skipped_existing: u32,
    pub skipped_headroom: u32,
    #[serde(default)]
    pub skipped_unsupported: u32,
    pub failed: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WireHarnessInstallState {
    Running,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireHarnessInstallProgress {
    pub install_id: String,
    pub harness_id: String,
    pub state: WireHarnessInstallState,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output_tail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HostEvent {
    ProjectionChanged {
        project_id: String,
        chat_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        projection_revision: Option<u64>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        text_delta_only: bool,
    },
    ChatStreamDelta(ChatStreamDelta),
    ArtifactsChanged {
        project_id: String,
        chat_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        artifact_id: Option<String>,
    },
    ArtifactsNotice(WireArtifactsNotice),
    SubthreadsChanged {
        project_id: String,
        parent_chat_id: String,
    },
    OpenRequestsChanged,
    HarnessesUpdated,
    HarnessRefreshFinished {
        error: Option<String>,
    },
    HarnessModelsReady {
        harness_id: String,
        models: Vec<ModelOption>,
    },
    CommandsChanged,
    McpServersChanged,
    PinnedAppsChanged,
    RepoStateChanged {
        project_id: Option<String>,
    },
    CloneProgress {
        clone_id: String,
        line: String,
    },
    SessionImportProgress(WireSessionImportProgress),
    HarnessInstallProgress(WireHarnessInstallProgress),
    QuotaUpdated(ProviderUsageSummaryDto),
    QuotaProbeFinished {
        summary: Option<ProviderUsageSummaryDto>,
        error: Option<String>,
    },
    SteerAccepted {
        chat_id: String,
        queue_id: u64,
    },
    SteerFallback {
        chat_id: String,
        queue_id: u64,
    },
    SendFailed {
        chat_id: String,
        prompt: String,
        error: String,
    },
    Toast {
        message: String,
        is_error: bool,
    },
    Resync,
    OpenExternalUrl {
        url: String,
    },
    RemotePortsChanged {
        ports: Vec<ListeningPort>,
    },
    ComputerLoad {
        is_low_on_memory: bool,
        is_overloaded: bool,
    },
    TerminalEnded {
        handle: u64,
    },
    BrowserMcpCommand {
        call_id: u64,
        owner: BrowserCommandOwner,
        command: HostBrowserRequest,
    },
    BrowserTabLifecycle {
        action: BrowserTabLifecycleAction,
    },
    HostShuttingDown {
        reason: String,
    },
}

impl HostEvent {
    pub fn projection_changed(project_id: impl Into<String>, chat_id: impl Into<String>) -> Self {
        Self::ProjectionChanged {
            project_id: project_id.into(),
            chat_id: chat_id.into(),
            projection_revision: None,
            text_delta_only: false,
        }
    }
}

// `HostEvent` carries `f64` quota percentages/costs and `ModelOption` (no `PartialEq`).
impl PartialEq for HostEvent {
    fn eq(&self, other: &Self) -> bool {
        serde_json::to_value(self).ok() == serde_json::to_value(other).ok()
    }
}

impl Eq for HostEvent {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SequencedHostEvent {
    pub event_log_id: Uuid,
    pub seq: u64,
    pub event: HostEvent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostEventEnvelope {
    pub host_id: HostId,
    pub event: HostEvent,
}
