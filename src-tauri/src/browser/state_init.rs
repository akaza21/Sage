use std::{
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64},
    },
};

use crate::launch_profile::LaunchProfile;

use super::{
    BrowserState, BrowserTabs, PopupRequests, annotate,
    profile::{browser_profile_dir, validate_project_roots},
};
use sage_browser::BrowsingHistory;

impl BrowserState {
    pub(crate) fn mark_agent_download_provenance(&self, tab_id: &str) {
        if let Ok(mut downloads) = self.downloads.lock() {
            downloads.set_provenance(tab_id, sage_browser::NavigationProvenance::Agent);
        }
    }

    pub(crate) fn new(
        profile: &LaunchProfile,
        ui_webview_dir: PathBuf,
        active_project_roots: &[PathBuf],
        next_number: u64,
    ) -> Result<Self, String> {
        if next_number == 0 {
            return Err("browser tab labels exhausted".into());
        }
        let profile_dir = browser_profile_dir(profile, ui_webview_dir, active_project_roots)?;
        let browsing_history = BrowsingHistory::open(
            profile
                .durable_dir()
                .join(sage_browser::BROWSING_HISTORY_FILE_NAME),
        );
        let pinned_apps = super::pinned_apps::PinnedApps::open(
            &profile
                .durable_dir()
                .join(sage_workbench_store::PINNED_APPS_FILE_NAME),
        );
        let mut tabs = BrowserTabs::new();
        tabs.next_number = next_number;
        tabs.browsing_history = browsing_history.clone();
        Ok(Self {
            profile_dir,
            tabs: Mutex::new(tabs),
            session_anchor: super::session_anchor::SessionAnchor::default(),
            downloads: Mutex::new(sage_browser::DownloadRegistry::default()),
            permissions: Mutex::new(sage_browser::SitePermissions::default()),
            popups: Mutex::new(PopupRequests::default()),
            annotate: annotate::Annotate::default(),
            clearing_data: AtomicBool::new(false),
            browsing_history,
            pinned_apps,
            residency_monitor: AtomicBool::new(false),
            cached_scale_factor: AtomicU64::new(0),
            device_updates: Mutex::new(()),
        })
    }

    pub(crate) fn attach_site_settings(
        &self,
        settings: sage_workbench_store::SettingsStore,
    ) -> Result<(), String> {
        self.permissions
            .lock()
            .map_err(|error| error.to_string())?
            .attach_store(crate::settings_store::SettingsSitePermissions(settings))
            .map_err(|error| error.to_string())
    }

    pub(crate) fn validate_project_roots(&self, roots: &[PathBuf]) -> Result<(), String> {
        validate_project_roots(
            &self.profile_dir,
            &roots.iter().map(PathBuf::as_path).collect::<Vec<_>>(),
        )
    }
}
