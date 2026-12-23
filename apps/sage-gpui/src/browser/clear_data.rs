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
use serde_json::{Value, json};
use url::Url;

use super::cdp_pipe::{CdpError, CdpPipeBus};
use super::shared_host::{
    live_shared_host_profile_dir, run_on_live_shared_host, shared_host_is_alive,
};

const HISTORY_PAGE: u32 = 100;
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

fn visited_origins(history: &BrowsingHistory) -> Result<HashSet<String>, String> {
    let mut origins = HashSet::new();
    let mut before = None;
    loop {
        let page = history
            .page(String::new(), before, HISTORY_PAGE)
            .map_err(|e| e.to_string())?;
        origins.extend(page.visits.iter().filter_map(|v| origin_of_url(&v.url)));
        before = page.next;
        if before.is_none() {
            return Ok(origins);
        }
    }
}

fn clear_origin_storage(bus: &CdpPipeBus, sid: &str, origin: &str) -> Result<(), CdpError> {
    bus.send_command(
        Some(sid),
        "Storage.clearDataForOrigin",
        json!({ "origin": origin, "storageTypes": "all" }),
    )
    .map(drop)
}

fn clear_parent_domain_cookies(bus: &CdpPipeBus, sid: &str, origin: &str) -> Result<(), CdpError> {
    let Some(host) = Url::parse(origin)
        .ok()
        .and_then(|url| url.host_str().map(|host| format!(".{host}")))
    else {
        return Ok(());
    };
    let reply = bus.send_command(Some(sid), "Network.getAllCookies", json!({}))?;
    for cookie in reply["cookies"].as_array().into_iter().flatten() {
        let reaches_host = cookie["domain"]
            .as_str()
            .is_some_and(|domain| domain.starts_with('.') && host.ends_with(domain));
        if reaches_host {
            let target: serde_json::Map<String, Value> = ["name", "domain", "path", "partitionKey"]
                .into_iter()
                .filter_map(|key| Some((key.to_owned(), cookie.get(key)?.clone())))
                .collect();
            bus.send_command(Some(sid), "Network.deleteCookies", Value::Object(target))?;
        }
    }
    Ok(())
}

/// Clears browsing history (by time range) and all-time cookies/site data/cache (`BP-7`).
///
/// Uses live CDP (`Storage.clearDataForOrigin`, `Network.clearBrowserCookies`,
/// `Network.clearBrowserCache`) when the shared Chromium host is running, and removes
/// offline profile storage directories under the profile lock when no running browser uses them.
pub fn clear_browsing_data(
    req: &ClearBrowsingDataRequest,
    history: &BrowsingHistory,
    browser_profile_dir: &Path,
) -> Result<ClearBrowsingDataReport, String> {
    let want_cookies = req.clear_cookies && req.range.allows_cookies_and_cache();
    let want_cache = req.clear_cache && req.range.allows_cookies_and_cache();
    let origins = if want_cookies {
        visited_origins(history)?
    } else {
        HashSet::new()
    };
    let mut report = ClearBrowsingDataReport::default();
    if want_cookies || want_cache {
        let live_on_profile =
            live_shared_host_profile_dir().as_deref() == Some(browser_profile_dir);
        if !live_on_profile {
            clear_offline_profile_storage(browser_profile_dir, want_cookies, want_cache)?;
        }
        let cleared_live = run_on_live_shared_host(|bus, sid| {
            if want_cookies {
                bus.send_command(Some(sid), "Network.clearBrowserCookies", json!({}))?;
                for origin in &origins {
                    clear_origin_storage(bus, sid, origin)?;
                }
            }
            if want_cache {
                bus.send_command(Some(sid), "Network.clearBrowserCache", json!({}))?;
            }
            Ok(())
        })?;
        if live_on_profile && !cleared_live {
            clear_offline_profile_storage(browser_profile_dir, want_cookies, want_cache)?;
        }
        super::snapshot_cache::scrub_profile_snapshots(browser_profile_dir);
        report.cookies_cleared = want_cookies;
        report.cache_cleared = want_cache;
    }
    if req.clear_history {
        let now_ms = sage_core::time::now_millis();
        report.history_removed = match req.range.cutoff_ms(now_ms) {
            None => {
                let removed = history.clear().map_err(|e| e.to_string())?;
                super::favicons::clear_cached_favicons();
                removed
            }
            Some(from_ms) => history
                .remove_range(from_ms, i64::MAX)
                .map_err(|e| e.to_string())?,
        };
    }
    Ok(report)
}

/// Clears cookies and site storage for one normalized HTTP(S) origin via CDP (`BP-7`, `P3-9`).
/// Returns `Err` when no live shared Chromium host is running, or when it runs on a temporary
/// profile, so callers never report false success.
pub fn clear_site_data_for_origin(raw_url_or_origin: &str) -> Result<(), String> {
    let origin = origin_of_url(raw_url_or_origin)
        .ok_or_else(|| "Only http:// and https:// sites have clearable site data.".to_owned())?;
    let profile_dir = live_shared_host_profile_dir();
    if profile_dir.is_none() && shared_host_is_alive() {
        return Err(
            "Another Sage window is using the browser profile. Clear this site in that window."
                .to_owned(),
        );
    }
    let ran = run_on_live_shared_host(|bus, sid| {
        clear_origin_storage(bus, sid, &origin)?;
        clear_parent_domain_cookies(bus, sid, &origin)
    })?;
    if !ran {
        return Err(
            "No live browser session is running; use Settings -> Browser -> Clear browsing data."
                .to_owned(),
        );
    }
    super::favicons::remove_cached_favicon(&origin);
    super::snapshot_cache::scrub_origin_snapshots(&origin, profile_dir.as_deref());
    Ok(())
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
            "Another Sage window is using the browser profile. Close it and try again.".to_owned()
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
        "File System",
    ];
    let cache_targets: &[&str] = &["Cache", "Code Cache", "GPUCache"];
    let targets = clear_cookies
        .then_some(cookie_targets)
        .into_iter()
        .chain(clear_cache.then_some(cache_targets))
        .flatten();
    for name in targets {
        let path = default_dir.join(name);
        let removed = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else if path.exists() {
            std::fs::remove_file(&path)
        } else {
            Ok(())
        };
        removed.map_err(|e| format!("Could not remove {name} from the browser profile: {e}"))?;
    }
    Ok(())
}
