mod classify;
mod groups;
mod history;
mod load;
mod platform_mem;
pub mod process_health;
mod sampler;
mod self_memory;
mod types;

pub use groups::normalize_cpu_percent;
pub use load::{ComputerLoad, LoadMeter, LoadReading, SteadyLoad};
pub use process_health::{
    DEFAULT_MAX_SOAK_GROWTH_PERCENT, GpuMemoryStatus, OwnerMemoryStat, OwnerRetentionClass,
    ProcessHealthSample, ProcessHealthSampler, SoakGrowthAssessment, evaluate_soak_growth,
    sample_current_process_health,
};
pub use sampler::ResourceMonitor;
pub use self_memory::{
    DEFAULT_SELF_MEMORY_TTL, MemorySample, SelfMemorySampler, UNAVAILABLE_RETRY_TTL,
};
pub use types::{
    IoSemantics, ProcessCategory, ResourceAggregate, ResourceHistoryBucket,
    ResourceHistoryResponse, ResourceProcessSample, ResourceSnapshot, ResourceTopProcess,
};

/// Sums resident memory (bytes) for an explicit bounded list of PIDs without enumerating the OS.
pub fn sum_rss_bytes_for_pids(pids: &[u32]) -> u64 {
    if pids.is_empty() {
        return 0;
    }
    let targets: Vec<sysinfo::Pid> = pids
        .iter()
        .take(64)
        .map(|&p| sysinfo::Pid::from_u32(p))
        .collect();
    let mut sys = sysinfo::System::new();
    sys.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&targets),
        false,
        sysinfo::ProcessRefreshKind::nothing().with_memory(),
    );
    targets
        .iter()
        .filter_map(|pid| sys.process(*pid))
        .map(|proc| proc.memory())
        .fold(0u64, u64::saturating_add)
}
