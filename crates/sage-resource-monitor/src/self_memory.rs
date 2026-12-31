//! Cached self-process RSS sampler (`#1415`).
//!
//! Keeps one reusable OS probe and caches ONLY the process memory reading for a
//! short bounded TTL so `HostStatus` bursts avoid recreating `sysinfo::System`
//! while callers continue reading live `active_turns`, `active_ptys`, and
//! `connected_clients` fresh on every request.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

use crate::platform_mem::read_self_rss_fast;

pub const DEFAULT_SELF_MEMORY_TTL: Duration = Duration::from_secs(2);
pub const UNAVAILABLE_RETRY_TTL: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemorySample {
    pub bytes: u64,
    pub age_ms: u64,
    pub refreshed: bool,
    pub available: bool,
}

#[derive(Clone, Copy)]
struct CachedMemory {
    bytes: u64,
    sampled_at: Instant,
    available: bool,
}

enum ProbeKind {
    OsSelf {
        pid: Pid,
        fallback_system: Option<Box<System>>,
    },
    Custom(Box<dyn FnMut() -> Option<u64> + Send>),
}

impl ProbeKind {
    fn sample(&mut self) -> Option<u64> {
        match self {
            Self::OsSelf {
                pid,
                fallback_system,
            } => {
                if let Some(bytes) = read_self_rss_fast() {
                    return Some(bytes);
                }
                let sys = fallback_system.get_or_insert_with(|| Box::new(System::new()));
                let targets = [*pid];
                sys.refresh_processes_specifics(
                    ProcessesToUpdate::Some(&targets),
                    false,
                    ProcessRefreshKind::nothing().with_memory(),
                );
                sys.process(*pid).map(|proc| proc.memory())
            }
            Self::Custom(probe) => probe(),
        }
    }
}

pub struct SelfMemorySampler {
    ttl: Duration,
    cached: Option<CachedMemory>,
    refresh_count: u64,
    probe: ProbeKind,
}

impl Default for SelfMemorySampler {
    fn default() -> Self {
        Self::new()
    }
}

impl SelfMemorySampler {
    pub fn new() -> Self {
        Self::with_ttl(DEFAULT_SELF_MEMORY_TTL)
    }

    pub fn with_ttl(ttl: Duration) -> Self {
        Self {
            ttl,
            cached: None,
            refresh_count: 0,
            probe: ProbeKind::OsSelf {
                pid: Pid::from_u32(std::process::id()),
                fallback_system: None,
            },
        }
    }

    pub fn with_probe<F>(ttl: Duration, probe: F) -> Self
    where
        F: FnMut() -> Option<u64> + Send + 'static,
    {
        Self {
            ttl,
            cached: None,
            refresh_count: 0,
            probe: ProbeKind::Custom(Box::new(probe)),
        }
    }

    pub const fn ttl(&self) -> Duration {
        self.ttl
    }

    pub const fn refresh_count(&self) -> u64 {
        self.refresh_count
    }

    pub fn invalidate(&mut self) {
        self.cached = None;
    }

    pub fn sample(&mut self) -> MemorySample {
        self.sample_at(Instant::now())
    }

    pub fn sample_at(&mut self, now: Instant) -> MemorySample {
        if let Some(cached) = self.cached {
            let age = now.saturating_duration_since(cached.sampled_at);
            let effective_ttl = if cached.available {
                self.ttl
            } else {
                self.ttl.min(UNAVAILABLE_RETRY_TTL)
            };
            if age < effective_ttl {
                return MemorySample {
                    bytes: cached.bytes,
                    age_ms: u64::try_from(age.as_millis()).unwrap_or(u64::MAX),
                    refreshed: false,
                    available: cached.available,
                };
            }
        }

        self.refresh_count = self.refresh_count.saturating_add(1);
        let (bytes, available) = match self.probe.sample() {
            Some(bytes) => (bytes, true),
            None => (0, false),
        };
        self.cached = Some(CachedMemory {
            bytes,
            sampled_at: now,
            available,
        });
        MemorySample {
            bytes,
            age_ms: 0,
            refreshed: true,
            available,
        }
    }
}
