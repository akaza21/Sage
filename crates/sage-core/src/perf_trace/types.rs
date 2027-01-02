use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const PERF_TRACE_ENV_VAR: &str = "SAGE_PERF_TRACE";
pub const TRACE_REPORT_SCHEMA_VERSION: u32 = 1;
pub const MAX_TRACE_ACTIONS: usize = 4_096;
pub const MAX_IN_FLIGHT_ACTIONS: usize = 512;
pub const MAX_SPANS_PER_ACTION: usize = 64;

#[derive(Debug, Error)]
pub enum PerfTraceError {
    #[error("perf trace I/O failed: {0}")]
    Io(#[source] std::io::Error),
    #[error("perf trace JSON encoding failed: {0}")]
    Serialize(#[source] serde_json::Error),
    #[error("perf trace output path is not configured")]
    NoOutputPath,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ActionId(pub u64);

impl ActionId {
    pub const fn raw(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    ChatSwitch,
    SyntheticTurn,
    ComposerInput,
    ViewSwitch,
    RemoteReconnect,
    StartupBoot,
    ArtifactSelect,
    EditorOpen,
    TerminalPaste,
    SoakCycle,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceStage {
    Input,
    RequestQueue,
    TransportWire,
    HostWorker,
    SqliteRead,
    Projection,
    ProviderWait,
    UiApply,
    FirstGpuiFrame,
    Settled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostLocality {
    Local,
    Remote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionOutcome {
    Completed,
    Cancelled,
    Superseded,
    Error,
    MissingFrame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireTraceSpan {
    pub stage: TraceStage,
    pub elapsed_us: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_us: Option<u64>,
    #[serde(default)]
    pub logical_bytes: u64,
    #[serde(default)]
    pub wire_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpanRecord {
    pub stage: TraceStage,
    pub started_offset_us: u64,
    pub elapsed_us: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_us: Option<u64>,
    #[serde(default)]
    pub logical_bytes: u64,
    #[serde(default)]
    pub wire_bytes: u64,
    #[serde(default)]
    pub cancelled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionTraceRecord {
    pub action_id: ActionId,
    pub kind: ActionKind,
    pub locality: HostLocality,
    pub outcome: ActionOutcome,
    pub started_offset_us: u64,
    pub total_elapsed_us: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_cpu_us: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_frame_us: Option<u64>,
    pub logical_bytes: u64,
    pub wire_bytes: u64,
    pub dropped_spans: u64,
    pub spans: Vec<SpanRecord>,
}
