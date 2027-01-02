//! Low-overhead OS-specific readers for current-process RSS, private memory,
//! open FDs/handles, and bounded GPU memory counters (`#1415`, `#1385`).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum GpuMemoryStatus {
    Available {
        dedicated_bytes: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shared_bytes: Option<u64>,
    },
    Unavailable {
        reason: String,
    },
}

pub(crate) struct OsSelfCounters {
    pub(crate) rss_bytes: Option<u64>,
    pub(crate) private_bytes: Option<u64>,
    pub(crate) open_handles: Option<u64>,
    pub(crate) gpu_memory: GpuMemoryStatus,
}

#[cfg(unix)]
fn unix_page_size() -> u64 {
    // SAFETY: `sysconf(_SC_PAGESIZE)` is thread-safe and reads a kernel constant.
    let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    u64::try_from(size).ok().filter(|&v| v > 0).unwrap_or(4096)
}

#[cfg(target_os = "linux")]
pub(crate) fn read_self_rss_fast() -> Option<u64> {
    let raw = std::fs::read_to_string("/proc/self/statm").ok()?;
    let mut fields = raw.split_whitespace();
    let _total_pages: u64 = fields.next()?.parse().ok()?;
    let resident_pages: u64 = fields.next()?.parse().ok()?;
    Some(resident_pages.saturating_mul(unix_page_size()))
}

#[cfg(target_os = "linux")]
fn parse_smaps_rollup(content: &str) -> (Option<u64>, Option<u64>) {
    let mut rss_kb: Option<u64> = None;
    let mut private_clean_kb: Option<u64> = None;
    let mut private_dirty_kb: Option<u64> = None;
    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else { continue };
        let Some(val) = parts.next().and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        match key {
            "Rss:" => rss_kb = Some(val),
            "Private_Clean:" => private_clean_kb = Some(val),
            "Private_Dirty:" => private_dirty_kb = Some(val),
            _ => {}
        }
    }
    let rss = rss_kb.map(|kb| kb.saturating_mul(1024));
    let private = match (private_clean_kb, private_dirty_kb) {
        (Some(clean), Some(dirty)) => Some(clean.saturating_add(dirty).saturating_mul(1024)),
        (Some(clean), None) => Some(clean.saturating_mul(1024)),
        (None, Some(dirty)) => Some(dirty.saturating_mul(1024)),
        (None, None) => None,
    };
    (rss, private)
}

#[cfg(target_os = "linux")]
fn parse_statm_rss_and_private() -> (Option<u64>, Option<u64>) {
    let Ok(raw) = std::fs::read_to_string("/proc/self/statm") else {
        return (None, None);
    };
    let mut fields = raw.split_whitespace();
    let _total: u64 = match fields.next().and_then(|v| v.parse().ok()) {
        Some(v) => v,
        None => return (None, None),
    };
    let resident: u64 = match fields.next().and_then(|v| v.parse().ok()) {
        Some(v) => v,
        None => return (None, None),
    };
    let shared: Option<u64> = fields.next().and_then(|v| v.parse().ok());
    let page = unix_page_size();
    let rss = Some(resident.saturating_mul(page));
    let private = shared.map(|s| resident.saturating_sub(s).saturating_mul(page));
    (rss, private)
}

#[cfg(target_os = "linux")]
fn parse_drm_size_bytes(raw_val: &str, unit: Option<&str>) -> Option<u64> {
    let val: u64 = raw_val.parse().ok()?;
    let mult = match unit {
        Some("KiB" | "kB") => 1024,
        Some("MiB" | "MB") => 1024 * 1024,
        Some("GiB" | "GB") => 1024 * 1024 * 1024,
        _ => 1,
    };
    Some(val.saturating_mul(mult))
}

#[cfg(target_os = "linux")]
fn probe_linux_drm_gpu_memory() -> GpuMemoryStatus {
    const MAX_FDINFO_ENTRIES: usize = 256;
    let Ok(entries) = std::fs::read_dir("/proc/self/fdinfo") else {
        return GpuMemoryStatus::Unavailable {
            reason: "linux /proc/self/fdinfo unavailable".into(),
        };
    };
    let mut vram_total = 0u64;
    let mut gtt_total = 0u64;
    let mut found_vram = false;
    let mut found_gtt = false;
    for entry in entries.take(MAX_FDINFO_ENTRIES).flatten() {
        let Ok(body) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        for line in body.lines() {
            let mut parts = line.split_whitespace();
            let Some(key) = parts.next() else { continue };
            let Some(val) = parts.next() else { continue };
            let unit = parts.next();
            if key == "drm-memory-vram:" || key == "drm-resident-vram:" {
                if let Some(bytes) = parse_drm_size_bytes(val, unit) {
                    vram_total = vram_total.saturating_add(bytes);
                    found_vram = true;
                }
            } else if (key == "drm-memory-gtt:" || key == "drm-resident-gtt:")
                && let Some(bytes) = parse_drm_size_bytes(val, unit)
            {
                gtt_total = gtt_total.saturating_add(bytes);
                found_gtt = true;
            }
        }
    }
    if found_vram {
        GpuMemoryStatus::Available {
            dedicated_bytes: vram_total,
            shared_bytes: found_gtt.then_some(gtt_total),
        }
    } else {
        GpuMemoryStatus::Unavailable {
            reason: "per-process DRM GPU memory counters unavailable".into(),
        }
    }
}

#[cfg(target_os = "linux")]
fn count_linux_open_fds() -> Option<u64> {
    let entries = std::fs::read_dir("/proc/self/fd").ok()?;
    let count = entries.count() as u64;
    // Subtract the directory descriptor held open by `read_dir` itself.
    Some(count.saturating_sub(1))
}

#[cfg(target_os = "linux")]
pub(crate) fn read_self_counters() -> OsSelfCounters {
    let (rss, private) = std::fs::read_to_string("/proc/self/smaps_rollup")
        .ok()
        .map(|raw| parse_smaps_rollup(&raw))
        .filter(|(rss, priv_b)| rss.is_some() || priv_b.is_some())
        .unwrap_or_else(parse_statm_rss_and_private);
    OsSelfCounters {
        rss_bytes: rss,
        private_bytes: private,
        open_handles: count_linux_open_fds(),
        gpu_memory: probe_linux_drm_gpu_memory(),
    }
}

#[cfg(target_os = "windows")]
mod win_impl {
    use windows_sys::Win32::Foundation::{BOOL, HANDLE};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct ProcessMemoryCountersEx {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
        private_usage: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn K32GetProcessMemoryInfo(
            process: HANDLE,
            ppsmemcounters: *mut ProcessMemoryCountersEx,
            cb: u32,
        ) -> BOOL;
    }

    pub(super) fn read_memory_counters() -> Option<(u64, u64)> {
        let mut counters = ProcessMemoryCountersEx {
            cb: std::mem::size_of::<ProcessMemoryCountersEx>() as u32,
            ..Default::default()
        };
        // SAFETY: `GetCurrentProcess` returns a valid pseudo-handle and `counters` is a
        // properly sized `PROCESS_MEMORY_COUNTERS_EX` struct initialized with `cb`.
        let ok =
            unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
        if ok == 0 {
            return None;
        }
        Some((
            counters.working_set_size as u64,
            counters.private_usage as u64,
        ))
    }

    pub(super) fn read_handle_count() -> Option<u64> {
        let mut count: u32 = 0;
        // SAFETY: `GetCurrentProcess` returns a valid pseudo-handle and `count` is a
        // valid mutable stack `u32`.
        let ok = unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) };
        (ok != 0).then_some(u64::from(count))
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn read_self_rss_fast() -> Option<u64> {
    win_impl::read_memory_counters().map(|(rss, _)| rss)
}

#[cfg(target_os = "windows")]
pub(crate) fn read_self_counters() -> OsSelfCounters {
    let mem = win_impl::read_memory_counters();
    OsSelfCounters {
        rss_bytes: mem.map(|(rss, _)| rss),
        private_bytes: mem.map(|(_, priv_b)| priv_b),
        open_handles: win_impl::read_handle_count(),
        gpu_memory: GpuMemoryStatus::Unavailable {
            reason: "per-process DXGI GPU memory counters unavailable in resource monitor".into(),
        },
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
pub(crate) fn read_self_rss_fast() -> Option<u64> {
    let _ = unix_page_size();
    None
}

#[cfg(all(unix, not(target_os = "linux")))]
pub(crate) fn read_self_counters() -> OsSelfCounters {
    let _ = unix_page_size();
    let open_handles = std::fs::read_dir("/dev/fd")
        .ok()
        .map(|entries| (entries.count() as u64).saturating_sub(1));
    OsSelfCounters {
        rss_bytes: None,
        private_bytes: None,
        open_handles,
        gpu_memory: GpuMemoryStatus::Unavailable {
            reason: "per-process GPU memory counters unavailable on this platform".into(),
        },
    }
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn read_self_rss_fast() -> Option<u64> {
    None
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn read_self_counters() -> OsSelfCounters {
    OsSelfCounters {
        rss_bytes: None,
        private_bytes: None,
        open_handles: None,
        gpu_memory: GpuMemoryStatus::Unavailable {
            reason: "per-process GPU memory counters unavailable on this platform".into(),
        },
    }
}
