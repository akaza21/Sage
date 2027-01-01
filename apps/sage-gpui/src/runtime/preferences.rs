//! Persisted UI preferences (local device name, sidebar enrichment, done chats, tray height),
//! and pinned browser apps for `BackendRuntime`.

use std::collections::HashSet;
use std::path::PathBuf;

/// Returns the platform-default Sage profile directory (`%APPDATA%/Sage/profile` on Windows,
/// `$HOME/Library/Application Support/Sage/profile` on macOS, `$XDG_DATA_HOME/sage/profile`
/// or `$HOME/.local/share/sage/profile` on other Unix platforms), or `None` when the base
/// environment variable is unset. Ignores `SAGE_PROFILE_DIR`.
pub fn default_os_sage_profile_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA").map(|base| PathBuf::from(base).join("Sage").join("profile"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|home| {
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("Sage")
                .join("profile")
        })
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share"))
            })
            .map(|base| base.join("sage").join("profile"))
    }
}

use sage_acp_service::QuotaProbeTrigger;
use sage_core::error::{AppError, AppResult};
use sage_db::provider_usage::ProviderUsageSummary;
use sage_workbench_store::{
    DevicePreferences, PinnedAppIconKind, PinnedAppRecord, PinnedAppScope, PinnedAppStore,
    SidebarEnrichment, canonical_app_origin, default_access_for_url, sanitize_pinned_app_title,
};
use uuid::Uuid;

use super::{BackendEvent, BackendRuntime};

impl BackendRuntime {
    pub fn provider_usage(&self) -> Option<ProviderUsageSummary> {
        self.inner.engine.provider_usage()
    }

    pub fn spawn_quota_probe(&self) {
        self.inner.engine.spawn_quota_probe();
    }

    pub fn spawn_quota_probe_with_trigger(&self, trigger: QuotaProbeTrigger) {
        self.inner.engine.spawn_quota_probe_with_trigger(trigger);
    }

    pub fn record_probed_commands(&self, harness_id: &str) {
        self.inner.engine.record_probed_commands(harness_id);
    }

    /// Auto-detects (if uncustomized) and returns local + remote device preferences.
    pub fn device_preferences(&self) -> DevicePreferences {
        self.settings()
            .device_preferences()
            .unwrap_or_else(|_| DevicePreferences::detected_default())
    }

    /// Persists a custom local device name (`Some`) or resets to the auto-detected OS name (`None`).
    pub fn set_local_device_name(&self, name: Option<&str>) -> AppResult<DevicePreferences> {
        self.settings().set_local_device_name(name)
    }

    pub fn sidebar_enrichment(&self) -> SidebarEnrichment {
        self.settings().sidebar_enrichment().unwrap_or_default()
    }

    pub fn set_sidebar_enrichment(&self, value: SidebarEnrichment) -> AppResult<SidebarEnrichment> {
        self.settings().set_sidebar_enrichment(value)
    }

    pub fn done_chat_ids(&self) -> HashSet<String> {
        self.settings().done_chat_ids().unwrap_or_default()
    }

    pub fn set_chat_done(&self, chat_id: &str, done: bool) -> AppResult<()> {
        self.settings().set_chat_done(chat_id, done)
    }

    pub fn keep_in_tray(&self) -> bool {
        self.settings().keep_in_tray().unwrap_or(false)
    }

    pub fn set_keep_in_tray(&self, enabled: bool) -> AppResult<bool> {
        self.settings().set_keep_in_tray(enabled)
    }

    /// Returns distinct chat IDs with non-terminal turns across all projects (including inactive ones).
    pub fn active_turn_chat_ids(&self) -> Vec<String> {
        self.inner.engine.active_turn_chat_ids()
    }

    /// Ground-truth count of chats with an active non-terminal turn across all projects.
    pub fn active_turn_count(&self) -> usize {
        self.inner.engine.active_turn_count() as usize
    }

    fn pinned_app_store(&self) -> AppResult<PinnedAppStore> {
        PinnedAppStore::open(
            &self
                .profile_dir()
                .join(sage_workbench_store::PINNED_APPS_FILE_NAME),
        )
        .map_err(|e| AppError::InvalidRequest(e.to_string()))
    }

    fn build_pinned_app_record(
        title: &str,
        raw_url: &str,
        project_id: Option<&str>,
    ) -> AppResult<PinnedAppRecord> {
        let (parsed, allowed_origin) =
            canonical_app_origin(raw_url).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let fallback_host = parsed.host_str().unwrap_or("app");
        let now = sage_core::time::now_millis();
        let (scope, scoped_pid) = match project_id.filter(|s| !s.is_empty()) {
            Some(pid) => (PinnedAppScope::Project, Some(pid.to_owned())),
            None => (PinnedAppScope::Global, None),
        };
        Ok(PinnedAppRecord {
            id: format!("app-{}", Uuid::new_v4()),
            title: sanitize_pinned_app_title(title, fallback_host),
            url: parsed.to_string(),
            allowed_origin,
            icon_kind: PinnedAppIconKind::Monogram,
            icon_value: title.chars().next().map(|c| c.to_uppercase().to_string()),
            scope,
            project_id: scoped_pid,
            agent_access: default_access_for_url(&parsed),
            keep_alive: false,
            sort_order: 0,
            last_active_at: now,
            created_at: now,
        })
    }

    pub fn pinned_apps(&self, project_id: Option<&str>) -> AppResult<(u64, Vec<PinnedAppRecord>)> {
        self.pinned_app_store()?
            .list_for_project(project_id)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))
    }

    pub fn add_pinned_app(
        &self,
        title: &str,
        raw_url: &str,
        project_id: Option<&str>,
    ) -> AppResult<(u64, Vec<PinnedAppRecord>)> {
        let record = Self::build_pinned_app_record(title, raw_url, project_id)?;
        let res = self
            .pinned_app_store()?
            .insert_and_list(record, project_id)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        self.emit(BackendEvent::PinnedAppsChanged);
        Ok(res)
    }

    pub fn toggle_pinned_app(
        &self,
        title: &str,
        raw_url: &str,
        project_id: Option<&str>,
    ) -> AppResult<(bool, u64, Vec<PinnedAppRecord>)> {
        let record = Self::build_pinned_app_record(title, raw_url, project_id)?;
        let res = self
            .pinned_app_store()?
            .toggle_url(record, project_id)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        self.emit(BackendEvent::PinnedAppsChanged);
        Ok(res)
    }

    pub fn delete_pinned_app(
        &self,
        id: &str,
        project_id: Option<&str>,
    ) -> AppResult<Vec<PinnedAppRecord>> {
        let store = self.pinned_app_store()?;
        store
            .delete(id)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        self.emit(BackendEvent::PinnedAppsChanged);
        store
            .list_for_project(project_id)
            .map(|(_, apps)| apps)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))
    }
}
