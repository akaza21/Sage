#[cfg(test)]
use std::fs;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

#[cfg(not(windows))]
use tauri::webview::NewWindowResponse;
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, State, Webview, WebviewBuilder,
    WebviewUrl,
};
use url::Url;

#[cfg(test)]
use crate::launch_profile::LaunchProfile;

pub(crate) mod annotate;
pub(crate) mod bounds;
pub(crate) mod browsing_history;
pub(crate) mod clear_data;
pub(crate) mod device;
pub(crate) mod devtools;
pub(crate) mod downloads;
pub(crate) mod ipc_guard;
pub(crate) mod lifecycle;
mod memory_target;
#[cfg(all(windows, feature = "native-lane"))]
pub mod native_lane;
pub(crate) mod navigation;
pub(crate) mod page_context;
pub(crate) mod page_controls;
pub(crate) use page_controls::open_external_link;
pub(crate) mod passwords;
pub(crate) mod pinned_apps;
mod platform;
pub(crate) mod popups;
pub(crate) mod profile;
pub(crate) mod residency;
mod session_anchor;
mod shortcuts;
pub(crate) mod site_permissions;
mod state_init;
pub(crate) mod state_query;
pub(crate) mod user_screenshot;
pub(crate) mod virtual_pool;
mod visibility;

#[cfg(test)]
use sage_browser::MAX_BROWSER_HISTORY;
use sage_browser::TabNavigation;
use sage_browser::{MAX_BROWSER_TABS, TeardownQuarantine};
#[cfg(test)]
use sage_core::browser_url::MAX_BROWSER_URL_BYTES;
use sage_core::browser_url::admit_url;
#[cfg(test)]
mod clear_conformance_tests;
#[cfg(test)]
mod policy_conformance_tests;
use popups::PopupRequests;
#[cfg(test)]
use popups::popup_target;
#[cfg(test)]
use profile::browser_profile_dir;

pub(crate) const LIVE_WEBVIEW_SOFT_CAP: usize = 2;
pub(crate) const MAX_CACHED_COVER_SNAPSHOTS: usize = 4;

pub(crate) struct BrowserState {
    profile_dir: PathBuf,
    tabs: Mutex<BrowserTabs<Webview>>,
    session_anchor: session_anchor::SessionAnchor,
    downloads: Mutex<sage_browser::DownloadRegistry>,
    permissions: Mutex<sage_browser::SitePermissions>,
    popups: Mutex<PopupRequests>,
    annotate: annotate::Annotate,
    clearing_data: AtomicBool,
    browsing_history: sage_browser::BrowsingHistory,
    pub(crate) pinned_apps: pinned_apps::PinnedApps,
    residency_monitor: AtomicBool,
    cached_scale_factor: AtomicU64,
    #[cfg_attr(
        not(windows),
        expect(dead_code, reason = "only the Windows build uses it")
    )]
    device_updates: Mutex<()>,
}

impl BrowserState {
    pub(crate) fn set_scale_factor(&self, scale: f64) {
        if scale.is_finite() && scale > 0.0 {
            self.cached_scale_factor
                .store(scale.to_bits(), Ordering::Release);
        }
    }

    pub(crate) fn scale_factor(&self, webview: &Webview) -> Result<f64, String> {
        let cached = f64::from_bits(self.cached_scale_factor.load(Ordering::Acquire));
        if cached.is_finite() && cached > 0.0 {
            return Ok(cached);
        }
        let live = webview
            .window()
            .scale_factor()
            .map_err(|error| error.to_string())?;
        self.set_scale_factor(live);
        Ok(live)
    }

    pub(crate) fn webview_for_tab(&self, label: &str) -> Option<Webview> {
        self.tabs.lock().ok()?.handle(label).cloned()
    }

    pub(crate) fn clear_teardown_after_window_destroy(&self) {
        self.session_anchor.clear_after_window_destroy();
        if let Ok(tabs) = self.tabs.lock() {
            tabs.teardown.clear_after_window_destroy();
        }
    }

    pub(crate) fn quarantine_failed_close(&self, label: &str) {
        if let Ok(tabs) = self.tabs.lock()
            && tabs.teardown.begin(label).is_ok()
        {
            tabs.teardown.mark_failed(label);
        }
    }

    #[cfg(windows)]
    pub(crate) fn close_for_shutdown(&self, label: &str) -> Result<(), String> {
        let webview = self
            .webview_for_tab(label)
            .ok_or("browser tab unavailable")?;
        webview.close().map_err(|error| error.to_string())?;
        self.tabs
            .lock()
            .map_err(|error| error.to_string())?
            .entries
            .remove(label);
        Ok(())
    }
}

struct BrowserTab<T> {
    handle: T,
    #[cfg(windows)]
    developer: devtools::developer_session::Slot,
    visibility: Arc<sage_browser::PageVisibility>,
    zoom_percent: u16,
    device: device::TabDevice,
    nav: TabNavigation,
    residency: residency::ResidencyTier,
    last_active_at: std::time::Instant,
    keep_alive: bool,
    covered: bool,
    cover_snapshot: Option<String>,
    cover_snapshot_at: Option<std::time::Instant>,
    last_cover_capture_at: Option<std::time::Instant>,
    cover_capture_pending: bool,
    agent: bool,
}

#[derive(Clone)]
struct BrowserSnapshot {
    loading: bool,
    title: Option<String>,
    favicon: Option<String>,
    zoom_percent: u16,
    device: device::DeviceHeld,
    navigation_id: Option<u64>,
    revision: u64,
    committed_url: Option<String>,
    error: Option<&'static str>,
    can_go_back: bool,
    can_go_forward: bool,
}

struct BrowserTabs<T> {
    next_number: u64,
    entries: BTreeMap<String, BrowserTab<T>>,
    hibernated: BTreeMap<String, residency::HibernatedTab>,
    opening: BTreeSet<String>,
    closing: BTreeSet<String>,
    hibernating: BTreeSet<String>,
    teardown: TeardownQuarantine,
    browsing_history: sage_browser::BrowsingHistory,
}

impl<T> BrowserTabs<T> {
    fn new() -> Self {
        Self {
            next_number: 1,
            entries: BTreeMap::new(),
            hibernated: BTreeMap::new(),
            opening: BTreeSet::new(),
            closing: BTreeSet::new(),
            hibernating: BTreeSet::new(),
            teardown: TeardownQuarantine::default(),
            browsing_history: sage_browser::BrowsingHistory::default(),
        }
    }

    fn reserve_label(&mut self) -> Result<String, String> {
        if self.entries.len() >= MAX_BROWSER_TABS {
            return Err("browser tab limit reached".into());
        }
        let number = self.next_number;
        self.next_number = number
            .checked_add(1)
            .ok_or("browser tab labels exhausted")?;
        Ok(format!("browser-{number}"))
    }

    fn reserve_open_label(&mut self) -> Result<String, String> {
        if self.slot_count() >= MAX_BROWSER_TABS {
            return Err("browser tab limit reached".into());
        }
        let label = self.reserve_label()?;
        self.opening.insert(label.clone());
        Ok(label)
    }

    fn slot_count(&self) -> usize {
        self.entries.len()
            + self.hibernated.len()
            + self
                .opening
                .iter()
                .filter(|label| {
                    !self.entries.contains_key(*label) && !self.hibernated.contains_key(*label)
                })
                .count()
            + self
                .closing
                .iter()
                .filter(|label| {
                    !self.entries.contains_key(*label)
                        && !self.hibernated.contains_key(*label)
                        && !self.opening.contains(*label)
                })
                .count()
    }

    fn insert(&mut self, label: String, handle: T, loading: bool) {
        self.entries.insert(
            label,
            BrowserTab {
                handle,
                #[cfg(windows)]
                developer: devtools::developer_session::Slot::default(),
                visibility: Arc::default(),
                zoom_percent: 100,
                device: device::TabDevice::default(),
                nav: TabNavigation::new(loading),
                residency: residency::ResidencyTier::Active,
                last_active_at: std::time::Instant::now(),
                keep_alive: false,
                covered: false,
                cover_snapshot: None,
                cover_snapshot_at: None,
                last_cover_capture_at: None,
                cover_capture_pending: false,
                agent: false,
            },
        );
    }

    pub(crate) fn set_keep_alive(&mut self, label: &str, keep_alive: bool) {
        if let Some(tab) = self.entries.get_mut(label) {
            tab.keep_alive = keep_alive;
        }
        if let Some(tab) = self.hibernated.get_mut(label) {
            tab.keep_alive = keep_alive;
        }
    }

    #[cfg(test)]
    fn contains(&self, label: &str) -> bool {
        self.entries.contains_key(label)
    }

    fn handle(&self, label: &str) -> Option<&T> {
        self.entries.get(label).map(|tab| &tab.handle)
    }

    fn snapshot(&self, label: &str) -> Option<BrowserSnapshot> {
        self.entries.get(label).map(|tab| BrowserSnapshot {
            loading: tab.nav.loading,
            title: tab.nav.title.clone(),
            favicon: tab.nav.favicon.clone(),
            zoom_percent: tab.zoom_percent,
            device: tab.device.held(),
            navigation_id: tab.nav.navigation_id,
            revision: tab.nav.revision,
            committed_url: if tab.nav.last_error.is_none() {
                tab.nav.committed_url.clone()
            } else {
                None
            },
            error: tab.nav.last_error,
            can_go_back: tab.nav.history.bounds().0,
            can_go_forward: tab.nav.history.bounds().1,
        })
    }

    fn openable_url(&self, label: &str) -> Result<String, String> {
        self.entries
            .get(label)
            .ok_or("browser tab unavailable")?
            .nav
            .openable_url()
            .map_err(|error| error.to_string())
    }

    fn set_zoom_percent(&mut self, label: &str, percent: u16) -> bool {
        let Some(tab) = self.entries.get_mut(label) else {
            return false;
        };
        tab.zoom_percent = percent;
        tab.cover_snapshot = None;
        tab.cover_snapshot_at = None;
        tab.nav.bump_revision();
        true
    }

    pub(crate) fn store_cover_snapshot_for_revision(
        &mut self,
        label: &str,
        expected_document_revision: u64,
        expected_zoom: u16,
        data_url: String,
        now: std::time::Instant,
    ) -> bool {
        let current = self.entries.get(label).is_some_and(|tab| {
            !tab.nav.loading
                && tab.nav.document_revision == expected_document_revision
                && tab.zoom_percent == expected_zoom
        });
        if !current {
            return false;
        }
        self.store_cover_snapshot(label, data_url, now);
        true
    }

    pub(crate) fn store_cover_snapshot(
        &mut self,
        label: &str,
        data_url: String,
        now: std::time::Instant,
    ) {
        if let Some(tab) = self.entries.get_mut(label) {
            tab.cover_snapshot = Some(data_url);
            tab.cover_snapshot_at = Some(now);
        }
        while self
            .entries
            .values()
            .filter(|tab| tab.cover_snapshot.is_some())
            .count()
            > MAX_CACHED_COVER_SNAPSHOTS
        {
            let oldest = self
                .entries
                .iter()
                .filter(|(key, tab)| key.as_str() != label && tab.cover_snapshot.is_some())
                .min_by_key(|(_, tab)| tab.cover_snapshot_at)
                .map(|(key, _)| key.clone());
            let Some(evict) = oldest else { break };
            if let Some(tab) = self.entries.get_mut(&evict) {
                tab.cover_snapshot = None;
                tab.cover_snapshot_at = None;
            }
        }
    }

    #[cfg(test)]
    fn history_len(&self, label: &str) -> Option<usize> {
        self.entries
            .get(label)
            .map(|tab| tab.nav.history.recent().count())
    }

    #[cfg(test)]
    fn close_with(
        &mut self,
        label: &str,
        close: impl FnOnce(&T) -> Result<(), String>,
    ) -> Result<(), String> {
        let tab = self.entries.get(label).ok_or("browser tab unavailable")?;
        close(&tab.handle)?;
        self.entries.remove(label);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
