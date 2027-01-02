//! Current-process health counters and soak-growth leak assessment (`#1385`).
//!
//! Samples resident memory (RSS), private memory bytes, open OS handles/FDs,
//! direct child & descendant process counts, and GPU memory status (reporting
//! explicit `Unavailable` when per-process counters cannot be queried).

use std::collections::{BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

pub use crate::platform_mem::GpuMemoryStatus;
use crate::platform_mem::read_self_counters;
use crate::sampler::MAX_REPORTED_PROCESSES;

pub const DEFAULT_MAX_SOAK_GROWTH_PERCENT: f64 = 5.0;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessHealthSample {
    pub pid: u32,
    pub rss_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_handles: Option<u64>,
    pub child_process_count: usize,
    pub descendant_pids: usize,
    pub gpu_memory: GpuMemoryStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnerRetentionClass {
    IntentionalWarmCache,
    ActiveCommand,
    UnboundedOrLeakedOwner,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerMemoryStat {
    pub owner_key: String,
    pub class: OwnerRetentionClass,
    pub live_bytes: u64,
    pub live_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap_count: Option<usize>,
    pub active_jobs: usize,
    pub active_subscriptions: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SoakGrowthAssessment {
    pub baseline_live_bytes: u64,
    pub final_live_bytes: u64,
    pub growth_percent: f64,
    pub max_allowed_growth_percent: f64,
    pub leaked_handles_delta: i64,
    pub leaked_descendants_delta: i64,
    pub leaked_jobs: usize,
    pub leaked_subscriptions: usize,
    pub suspect_owners: Vec<String>,
    pub passed: bool,
}

/// Current-process health sampler reporting RSS, private bytes, open handles,
/// and descendant PID counts without retaining `/proc/*/stat` file descriptors
/// between samples (`#1385`).
pub struct ProcessHealthSampler;

impl Default for ProcessHealthSampler {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessHealthSampler {
    pub fn new() -> Self {
        Self
    }

    pub fn sample_current(&mut self) -> ProcessHealthSample {
        let root_pid = std::process::id();
        let counters = read_self_counters();

        let refresh_kind = if counters.rss_bytes.is_none() {
            ProcessRefreshKind::nothing().with_memory()
        } else {
            ProcessRefreshKind::nothing()
        };
        let mut system = System::new();
        system.refresh_processes_specifics(ProcessesToUpdate::All, true, refresh_kind);

        let rss_bytes = counters.rss_bytes.unwrap_or_else(|| {
            system
                .process(Pid::from_u32(root_pid))
                .map_or(0, |proc| proc.memory())
        });
        let (child_process_count, descendant_pids) =
            count_descendants(&system, root_pid, MAX_REPORTED_PROCESSES);

        ProcessHealthSample {
            pid: root_pid,
            rss_bytes,
            private_bytes: counters.private_bytes,
            open_handles: counters.open_handles,
            child_process_count,
            descendant_pids,
            gpu_memory: counters.gpu_memory,
        }
    }
}

/// One-shot convenience helper sampling the current process's health counters.
pub fn sample_current_process_health() -> ProcessHealthSample {
    ProcessHealthSampler::new().sample_current()
}

fn count_descendants(system: &System, root_pid: u32, max_nodes: usize) -> (usize, usize) {
    let mut children: HashMap<u32, Vec<(u32, u64)>> = HashMap::new();
    let mut root_start = 0u64;
    for (pid, proc) in system.processes() {
        let pid_u32 = pid.as_u32();
        let start = proc.start_time();
        if pid_u32 == root_pid {
            root_start = start;
        }
        if let Some(parent) = proc.parent() {
            children
                .entry(parent.as_u32())
                .or_default()
                .push((pid_u32, start));
        }
    }

    let mut direct_children = 0usize;
    let mut descendants = 0usize;
    let mut seen: HashSet<u32> = HashSet::from([root_pid]);
    let mut stack: Vec<(u32, u64, usize)> = vec![(root_pid, root_start, 0)];

    while let Some((pid, start_time, depth)) = stack.pop() {
        if descendants >= max_nodes {
            break;
        }
        let Some(kids) = children.get(&pid) else {
            continue;
        };
        for &(kid_pid, kid_start) in kids {
            if kid_start < start_time || !seen.insert(kid_pid) {
                continue;
            }
            if depth == 0 {
                direct_children = direct_children.saturating_add(1);
            }
            descendants = descendants.saturating_add(1);
            if descendants >= max_nodes {
                break;
            }
            stack.push((kid_pid, kid_start, depth.saturating_add(1)));
        }
    }
    (direct_children, descendants)
}

/// Evaluates settled baseline (e.g. cycle 10) vs final (e.g. cycle 30) process health
/// and per-owner live stats against `#1385` leak budgets, attributing suspects by owner key.
pub fn evaluate_soak_growth(
    baseline_health: &ProcessHealthSample,
    baseline_owners: &[OwnerMemoryStat],
    final_health: &ProcessHealthSample,
    final_owners: &[OwnerMemoryStat],
    max_allowed_growth_percent: f64,
) -> SoakGrowthAssessment {
    let base_map: HashMap<&str, &OwnerMemoryStat> = baseline_owners
        .iter()
        .map(|o| (o.owner_key.as_str(), o))
        .collect();

    let baseline_live_bytes: u64 = baseline_owners
        .iter()
        .map(|o| o.live_bytes)
        .fold(0u64, u64::saturating_add);
    let final_live_bytes: u64 = final_owners
        .iter()
        .map(|o| o.live_bytes)
        .fold(0u64, u64::saturating_add);

    let growth_percent = if baseline_live_bytes == 0 {
        if final_live_bytes == 0 { 0.0 } else { 100.0 }
    } else if final_live_bytes <= baseline_live_bytes {
        0.0
    } else {
        let delta = (final_live_bytes - baseline_live_bytes) as f64;
        (delta / baseline_live_bytes as f64) * 100.0
    };

    let leaked_handles_delta = match (baseline_health.open_handles, final_health.open_handles) {
        (Some(before), Some(after)) => {
            (after as i128 - before as i128).clamp(i64::MIN as i128, i64::MAX as i128) as i64
        }
        _ => 0,
    };
    let leaked_descendants_delta = (final_health.descendant_pids as i128
        - baseline_health.descendant_pids as i128)
        .clamp(i64::MIN as i128, i64::MAX as i128) as i64;

    let mut leaked_jobs = 0usize;
    let mut leaked_subscriptions = 0usize;
    let mut suspects = BTreeSet::new();
    let mut growing_owners: Vec<(u64, &str)> = Vec::new();

    for owner in final_owners {
        leaked_jobs = leaked_jobs.saturating_add(owner.active_jobs);
        leaked_subscriptions = leaked_subscriptions.saturating_add(owner.active_subscriptions);

        let prev = base_map.get(owner.owner_key.as_str()).copied();
        let prev_bytes = prev.map_or(0, |p| p.live_bytes);
        let prev_count = prev.map_or(0, |p| p.live_count);
        let byte_growth = owner.live_bytes.saturating_sub(prev_bytes);

        let over_byte_cap = owner.cap_bytes.is_some_and(|cap| owner.live_bytes > cap);
        let over_count_cap = owner.cap_count.is_some_and(|cap| owner.live_count > cap);
        let explicit_leak_owner = owner.class == OwnerRetentionClass::UnboundedOrLeakedOwner
            && (owner.live_bytes > prev_bytes || owner.live_count > prev_count);
        let active_after_settle = owner.active_jobs > 0 || owner.active_subscriptions > 0;

        if over_byte_cap || over_count_cap || explicit_leak_owner || active_after_settle {
            suspects.insert(owner.owner_key.clone());
        }
        if byte_growth > 0 {
            growing_owners.push((byte_growth, owner.owner_key.as_str()));
        }
    }

    let growth_exceeded = growth_percent > max_allowed_growth_percent;
    if growth_exceeded && suspects.is_empty() {
        growing_owners.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        for (_, key) in growing_owners {
            suspects.insert(key.to_owned());
        }
    }

    let passed = !growth_exceeded
        && leaked_handles_delta <= 0
        && leaked_descendants_delta <= 0
        && leaked_jobs == 0
        && leaked_subscriptions == 0
        && suspects.is_empty();

    SoakGrowthAssessment {
        baseline_live_bytes,
        final_live_bytes,
        growth_percent,
        max_allowed_growth_percent,
        leaked_handles_delta,
        leaked_descendants_delta,
        leaked_jobs,
        leaked_subscriptions,
        suspect_owners: suspects.into_iter().collect(),
        passed,
    }
}
