//! Cookies, site data, cache, and time-ranged browsing history clearing (`BP-7`).
//!
//! History clearing supports time ranges (`Last hour`..`All time`) backed by
//! `sage_browser::BrowsingHistory`. Because Chromium CDP cookies carry no creation timestamp
//! and cache has no time-ranged API (`BROWSER-PARITY-SPEC.md` d3/e11), cookies and cache
//! clearing are strictly all-time (or per-site via `Storage.clearDataForOrigin`).

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::path::Path;

use sage_browser::BrowsingHistory;
use serde_json::json;

use super::shared_host::run_on_live_shared_host;

const MAX_ORIGINS_FOR_CLEAR: usize = 256;
const HOUR_MS: i64 = 60 * 60 * 1000;
const DAY_MS: i64 = 24 * HOUR_MS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClearTimeRange {
    LastHour,
    Last24Hours,
    Last7Days,
    Last4Weeks,
    #[default]
    AllTime,
}

impl ClearTimeRange {
    pub const ALL: [Self; 5] = [
        Self::LastHour,
        Self::Last24Hours,
        Self::Last7Days,
        Self::Last4Weeks,
        Self::AllTime,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::LastHour => "last-hour",
            Self::Last24Hours => "last-24h",
            Self::Last7Days => "last-7d",
            Self::Last4Weeks => "last-4w",
            Self::AllTime => "all-time",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::LastHour => "Last hour",
            Self::Last24Hours => "Last 24 hours",
            Self::Last7Days => "Last 7 days",
            Self::Last4Weeks => "Last 4 weeks",
            Self::AllTime => "All time",
        }
    }

    pub const fn allows_cookies_and_cache(self) -> bool {
        matches!(self, Self::AllTime)
    }

    pub const fn cutoff_ms(self, now_ms: i64) -> Option<i64> {
        let delta = match self {
            Self::LastHour => HOUR_MS,
            Self::Last24Hours => DAY_MS,
            Self::Last7Days => 7 * DAY_MS,
            Self::Last4Weeks => 28 * DAY_MS,
            Self::AllTime => return None,
        };
        Some(now_ms.saturating_sub(delta))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClearBrowsingDataRequest {
    pub range: ClearTimeRange,
    pub clear_history: bool,
    pub clear_cookies: bool,
    pub clear_cache: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ClearBrowsingDataReport {
    pub history_removed: usize,
    pub cookies_cleared: bool,
    pub cache_cleared: bool,
}

pub use super::omnibox_rules::origin_of_url;

fn collect_recent_origins(history: &BrowsingHistory) -> Vec<String> {
    let Ok(page) = history.page(String::new(), None, MAX_ORIGINS_FOR_CLEAR as u32) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for visit in page.visits {
        if let Some(origin) = origin_of_url(&visit.url)
            && seen.insert(origin.clone())
        {
            out.push(origin);
            if out.len() >= MAX_ORIGINS_FOR_CLEAR {
                break;
            }
        }
    }
    out
}

/// Clears browsing history (by time range) and all-time cookies/site data/cache (`BP-7`).
///
/// Uses live CDP (`Storage.clearDataForOrigin`, `Network.clearBrowserCookies`,
/// `Network.clearBrowserCache`) when the shared Chromium host is running, and removes
/// offline profile storage directories under the profile lock when all tabs are unloaded.
pub fn clear_browsing_data(
    req: &ClearBrowsingDataRequest,
    history: &BrowsingHistory,
    browser_profile_dir: &Path,
) -> Result<ClearBrowsingDataReport, String> {
    let want_cookies = req.clear_cookies && req.range.allows_cookies_and_cache();
    let want_cache = req.clear_cache && req.range.allows_cookies_and_cache();
    let origins = if want_cookies {
        collect_recent_origins(history)
    } else {
        Vec::new()
    };

    let mut report = ClearBrowsingDataReport::default();
    if req.clear_history {
        let now_ms = sage_core::time::now_millis();
        report.history_removed = match req.range.cutoff_ms(now_ms) {
            None => {
                super::favicons::clear_cached_favicons();
                history.clear().map_err(|e| e.to_string())?
            }
            Some(from_ms) => history
                .remove_range(from_ms, i64::MAX)
                .map_err(|e| e.to_string())?,
        };
    }

    if want_cookies || want_cache {
        let cleared_live = run_on_live_shared_host(|bus, sid| {
            if want_cookies {
                let _ = bus.send_command(Some(sid), "Network.clearBrowserCookies", json!({}));
                // P3-10: wildcard origin clears storage even for origins beyond the top-256 history cap.
                let _ = bus.send_command(
                    Some(sid),
                    "Storage.clearDataForOrigin",
                    json!({ "origin": "*", "storageTypes": "all" }),
                );
                for origin in &origins {
                    let _ = bus.send_command(
                        Some(sid),
                        "Storage.clearDataForOrigin",
                        json!({ "origin": origin, "storageTypes": "all" }),
                    );
                }
            }
            if want_cache {
                let _ = bus.send_command(Some(sid), "Network.clearBrowserCache", json!({}));
            }
        });
        if cleared_live {
            report.cookies_cleared = want_cookies;
            report.cache_cleared = want_cache;
        } else {
            clear_offline_profile_storage(browser_profile_dir, want_cookies, want_cache)?;
            report.cookies_cleared = want_cookies;
            report.cache_cleared = want_cache;
        }
    }
    Ok(report)
}

/// Clears cookies and site storage for one normalized HTTP(S) origin via CDP (`BP-7`, `P3-9`).
/// Returns `Err` when no live shared Chromium host is running so callers never report false success.
pub fn clear_site_data_for_origin(raw_url_or_origin: &str) -> Result<bool, String> {
    let origin = origin_of_url(raw_url_or_origin)
        .ok_or_else(|| "Only http:// and https:// sites have clearable site data.".to_owned())?;
    let ran = run_on_live_shared_host(|bus, sid| {
        let _ = bus.send_command(
            Some(sid),
            "Storage.clearDataForOrigin",
            json!({ "origin": origin, "storageTypes": "all" }),
        );
    });
    if !ran {
        return Err(
            "No live browser session is running; use Settings -> Browser -> Clear browsing data."
                .to_owned(),
        );
    }
    Ok(true)
}

fn clear_offline_profile_storage(
    browser_profile_dir: &Path,
    clear_cookies: bool,
    clear_cache: bool,
) -> Result<(), String> {
    if !browser_profile_dir.is_dir() {
        return Ok(());
    }
    let lock_path = browser_profile_dir.join(".sage-browser-profile.lock");
    let _lock = if lock_path.exists() {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lock_path)
            .map_err(|e| format!("Failed to open browser profile lock: {e}"))?;
        file.try_lock().map_err(|_| {
            "Another Sage window is using the browser profile; close it to clear offline cookies."
                .to_owned()
        })?;
        Some(file)
    } else {
        None
    };

    let default_dir = browser_profile_dir.join("Default");
    if !default_dir.is_dir() {
        return Ok(());
    }
    let cookie_targets: &[&str] = &[
        "Cookies",
        "Cookies-journal",
        "Network",
        "Local Storage",
        "Session Storage",
        "IndexedDB",
        "Service Worker",
        "WebStorage",
    ];
    let cache_targets: &[&str] = &["Cache", "Code Cache", "GPUCache"];
    let remove_entry = |name: &str| {
        let path = default_dir.join(name);
        if path.is_dir() {
            let _ = std::fs::remove_dir_all(&path);
        } else if path.exists() {
            let _ = std::fs::remove_file(&path);
        }
    };
    if clear_cookies {
        for name in cookie_targets {
            remove_entry(name);
        }
    }
    if clear_cache {
        for name in cache_targets {
            remove_entry(name);
        }
    }
    Ok(())
}
