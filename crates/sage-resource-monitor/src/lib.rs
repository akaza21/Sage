mod classify;
mod groups;
mod history;
mod load;
mod platform_mem;
pub mod process_health;
mod sampler;
mod self_memory;
mod types;

use std::collections::HashSet;

pub use classify::classify_browser_role;
pub use groups::normalize_cpu_percent;
pub use load::{ComputerLoad, LoadMeter, LoadReading, SteadyLoad};
pub use platform_mem::{parse_smaps_rollup_pss_bytes, platform_memory_accounting};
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
    BrowserProcessRole, IoSemantics, MemoryAccountingKind, PidMemoryBreakdown, ProcessCategory,
    ResourceAggregate, ResourceHistoryBucket, ResourceHistoryResponse, ResourceProcessSample,
    ResourceSnapshot, ResourceTopProcess,
};

const MAX_PID_SUM_COUNT: usize = 64;

fn dedup_pids(pids: &[u32]) -> Vec<u32> {
    let mut seen = HashSet::new();
    let mut unique = Vec::new();
    for &pid in pids {
        if pid != 0 && seen.insert(pid) {
            unique.push(pid);
            if unique.len() >= MAX_PID_SUM_COUNT {
                break;
            }
        }
    }
    unique
}

/// Sums resident memory (bytes) for an explicit bounded list of PIDs without enumerating the OS.
pub fn sum_rss_bytes_for_pids(pids: &[u32]) -> u64 {
    let unique = dedup_pids(pids);
    if unique.is_empty() {
        return 0;
    }
    let targets: Vec<sysinfo::Pid> = unique.iter().map(|&p| sysinfo::Pid::from_u32(p)).collect();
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

/// Computes both OS-native non-double-counted unique memory and summed RSS for up to 64 unique PIDs.
pub fn sum_memory_breakdown_for_pids(pids: &[u32]) -> PidMemoryBreakdown {
    let platform = platform_memory_accounting();
    let unique = dedup_pids(pids);
    if unique.is_empty() {
        return PidMemoryBreakdown {
            unique_bytes: 0,
            rss_bytes: 0,
            accounting: platform,
            sampled_pids: 0,
        };
    }
    let targets: Vec<sysinfo::Pid> = unique.iter().map(|&p| sysinfo::Pid::from_u32(p)).collect();
    let mut sys = sysinfo::System::new();
    sys.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&targets),
        false,
        sysinfo::ProcessRefreshKind::nothing().with_memory(),
    );
    let mut rss_total = 0u64;
    let mut unique_total = 0u64;
    let mut sampled_pids = 0usize;
    let (mut any_os_unique, mut any_fallback) = (false, false);
    for pid in unique {
        let proc_rss = sys
            .process(sysinfo::Pid::from_u32(pid))
            .map(|proc| proc.memory());
        let os_unique = platform_mem::read_pid_unique_memory_bytes(pid);
        if proc_rss.is_none() && os_unique.is_none() {
            continue;
        }
        sampled_pids += 1;
        let rss = proc_rss.unwrap_or(0);
        let unique_bytes = match os_unique {
            Some(bytes) => {
                any_os_unique = true;
                if rss > 0 && platform != MemoryAccountingKind::PhysicalFootprint {
                    bytes.min(rss)
                } else {
                    bytes
                }
            }
            None => {
                any_fallback = true;
                rss
            }
        };
        rss_total = rss_total.saturating_add(rss);
        unique_total = unique_total.saturating_add(unique_bytes);
    }
    let accounting = if sampled_pids > 0 && !any_os_unique && any_fallback {
        MemoryAccountingKind::ResidentSetSize
    } else {
        platform
    };
    PidMemoryBreakdown {
        unique_bytes: unique_total,
        rss_bytes: rss_total,
        accounting,
        sampled_pids,
    }
}

/// Sums OS-native non-double-counted memory (bytes) for up to 64 unique PIDs.
pub fn sum_unique_memory_bytes_for_pids(pids: &[u32]) -> (u64, MemoryAccountingKind) {
    let breakdown = sum_memory_breakdown_for_pids(pids);
    (breakdown.unique_bytes, breakdown.accounting)
}
