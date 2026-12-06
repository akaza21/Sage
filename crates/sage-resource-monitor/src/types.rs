use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum IoSemantics {
    Storage,
    AllIo,
    Unavailable,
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
    pub harness_group: Option<String>,
    pub cpu_percent: f64,
    pub cpu_time_ms: u64,
    pub rss_bytes: u64,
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
