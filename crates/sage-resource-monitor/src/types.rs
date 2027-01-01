use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum IoSemantics {
    Storage,
    AllIo,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum MemoryAccountingKind {
    PrivateWorkingSet,
    ProportionalSetSize,
    PhysicalFootprint,
    #[default]
    ResidentSetSize,
}

impl MemoryAccountingKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::PrivateWorkingSet => "Private Working Set",
            Self::ProportionalSetSize => "Proportional Set Size (PSS)",
            Self::PhysicalFootprint => "Physical Footprint",
            Self::ResidentSetSize => "Resident Memory (RSS)",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::PrivateWorkingSet => "Private WS",
            Self::ProportionalSetSize => "PSS",
            Self::PhysicalFootprint => "Footprint",
            Self::ResidentSetSize => "RSS",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum BrowserProcessRole {
    Browser,
    PageRenderer,
    Gpu,
    Network,
    Storage,
    Audio,
    VideoCapture,
    CrashHandler,
    Zygote,
    Utility,
}

impl BrowserProcessRole {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Browser => "Browser",
            Self::PageRenderer => "Page / Renderer",
            Self::Gpu => "GPU",
            Self::Network => "Network",
            Self::Storage => "Storage",
            Self::Audio => "Audio",
            Self::VideoCapture => "Video Capture",
            Self::CrashHandler => "Crash Handler",
            Self::Zygote => "Zygote",
            Self::Utility => "Utility",
        }
    }

    pub const fn sort_rank(self) -> u8 {
        match self {
            Self::Browser => 0,
            Self::PageRenderer => 1,
            Self::Gpu => 2,
            Self::Network => 3,
            Self::Storage => 4,
            Self::Audio => 5,
            Self::VideoCapture => 6,
            Self::CrashHandler => 7,
            Self::Zygote => 8,
            Self::Utility => 9,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PidMemoryBreakdown {
    pub unique_bytes: u64,
    pub rss_bytes: u64,
    pub accounting: MemoryAccountingKind,
    pub sampled_pids: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProcessCategory {
    App,
    Harness,
    Terminal,
    AppChild,
    WebviewMain,
    WebviewRenderer,
    WebviewGpu,
    WebviewUtility,
}

impl ProcessCategory {
    pub const fn is_browser(self) -> bool {
        matches!(
            self,
            Self::WebviewMain | Self::WebviewRenderer | Self::WebviewGpu | Self::WebviewUtility
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceProcessSample {
    pub identity_key: String,
    pub pid: u32,
    pub parent_pid: Option<u32>,
    pub depth: u16,
    pub start_time_ms: u64,
    pub name: String,
    pub command: String,
    pub category: ProcessCategory,
    pub browser_role: Option<BrowserProcessRole>,
    pub harness_group: Option<String>,
    pub cpu_percent: f64,
    pub cpu_time_ms: u64,
    pub rss_bytes: u64,
    pub unique_memory_bytes: u64,
    pub io_read_bytes_per_second: f64,
    pub io_write_bytes_per_second: f64,
    pub io_read_bytes_total: u64,
    pub io_write_bytes_total: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceAggregate {
    pub process_count: usize,
    pub current_cpu_percent: f64,
    pub observed_cpu_time_ms: u64,
    pub current_rss_bytes: u64,
    pub peak_rss_bytes: u64,
    pub current_memory_bytes: u64,
    pub peak_memory_bytes: u64,
    pub io_read_bytes_per_second: f64,
    pub io_write_bytes_per_second: f64,
    pub io_read_bytes_total: u64,
    pub io_write_bytes_total: u64,
    pub process_starts: u64,
    pub process_exits: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceSnapshot {
    pub sampled_at_ms: u64,
    pub sampling_interval_ms: u64,
    pub active: bool,
    pub io_semantics: IoSemantics,
    pub memory_accounting: MemoryAccountingKind,
    pub collection_duration_micros: u64,
    pub scanned_process_count: usize,
    pub retained_process_count: usize,
    pub all: ResourceAggregate,
    pub app_and_agents: ResourceAggregate,
    pub harnesses: ResourceAggregate,
    pub webview: ResourceAggregate,
    pub processes: Vec<ResourceProcessSample>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceHistoryBucket {
    pub bucket_start_ms: u64,
    pub bucket_end_ms: u64,
    pub sample_count: usize,
    pub avg_cpu_percent: f64,
    pub max_cpu_percent: f64,
    pub avg_rss_bytes: u64,
    pub max_rss_bytes: u64,
    pub io_read_bytes: u64,
    pub io_write_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceTopProcess {
    pub identity_key: String,
    pub pid: u32,
    pub name: String,
    pub category: ProcessCategory,
    pub harness_group: Option<String>,
    pub avg_cpu_percent: f64,
    pub peak_rss_bytes: u64,
    pub io_read_bytes: u64,
    pub io_write_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceHistoryResponse {
    pub window_ms: u64,
    pub bucket_ms: u64,
    pub buckets: Vec<ResourceHistoryBucket>,
    pub top_processes: Vec<ResourceTopProcess>,
}
