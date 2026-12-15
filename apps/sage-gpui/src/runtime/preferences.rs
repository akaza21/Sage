//! Persisted UI preferences (local device name, sidebar enrichment, done chats, tray height),
//! pinned browser apps, and linked GitHub pull request resolution for `BackendRuntime`.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use sage_acp_service::pull_requests::{parse_github_pr_url, resolve_github_pr};
use sage_acp_service::{ProviderUsageSummaryDto, QuotaProbeTrigger};
use sage_core::error::{AppError, AppResult};
use sage_workbench_store::{
    ChatPullRequest, DevicePreferences, PinnedAppIconKind, PinnedAppRecord, PinnedAppScope,
    PinnedAppStore, SidebarEnrichment, canonical_app_origin, default_access_for_url,
    sanitize_pinned_app_title,
};
use uuid::Uuid;

use super::{BackendEvent, BackendRuntime};

impl BackendRuntime {
    /// Instant persisted/cached provider usage read (0ms CLI stall, safe on UI init).
    pub fn provider_usage(&self) -> Option<ProviderUsageSummaryDto> {
        self.inner.acp.cached_provider_quotas().ok()
    }

    /// Probes real usage/quotas and records probed slash commands across admitted harnesses
    /// on a background thread for an explicit manual refresh.
    pub fn spawn_quota_probe(&self) {
        self.spawn_quota_probe_with_trigger(QuotaProbeTrigger::ManualRefresh);
    }

    /// Probes real usage/quotas according to `trigger` and window focus state (`W4`/`V5`).
    /// Never spawns any background probe while the app is unfocused, deduplicates concurrent
    /// launches via an in-flight guard, and skips `usage_probe_on_demand_only` harnesses on
    /// unsolicited background discovery.
    pub fn spawn_quota_probe_with_trigger(&self, trigger: QuotaProbeTrigger) {
        if sage_acp_core::visibility::is_window_minimized() {
            return;
        }
        if self
            .inner
            .quota_probe_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        struct InFlightGuard(Arc<super::RuntimeInner>);
        impl Drop for InFlightGuard {
            fn drop(&mut self) {
                self.0.quota_probe_in_flight.store(false, Ordering::Release);
            }
        }
        let guard = InFlightGuard(self.inner.clone());
        let rt = self.clone();
        if std::thread::Builder::new()
            .name("sage-quota-probe".into())
            .spawn(move || {
                let _guard = guard;
                for h in rt.harness_definitions() {
                    rt.record_probed_commands(&h.id);
                }
                if let Ok(summary) = rt.inner.acp.probe_provider_quotas_with_trigger(&trigger) {
                    rt.emit(BackendEvent::QuotaUpdated(summary));
                }
            })
            .is_err()
        {
            self.inner
                .quota_probe_in_flight
                .store(false, Ordering::Release);
        }
    }

    /// Persists newly probed slash commands for a harness off the render path.
    pub fn record_probed_commands(&self, harness_id: &str) {
        let _ = self
            .inner
            .harnesses
            .record_probed_commands(&self.inner.settings, harness_id);
    }

    /// Auto-detects (if uncustomized) and returns local + remote device preferences.
    pub fn device_preferences(&self) -> DevicePreferences {
        self.inner
            .settings
            .device_preferences()
            .unwrap_or_else(|_| DevicePreferences::detected_default())
    }

    /// Persists a custom local device name (`Some`) or resets to the auto-detected OS name (`None`).
    pub fn set_local_device_name(&self, name: Option<&str>) -> AppResult<DevicePreferences> {
        self.inner.settings.set_local_device_name(name)
    }

    pub fn sidebar_enrichment(&self) -> SidebarEnrichment {
        self.inner.settings.sidebar_enrichment().unwrap_or_default()
    }

    pub fn set_sidebar_enrichment(&self, value: SidebarEnrichment) -> AppResult<SidebarEnrichment> {
        self.inner.settings.set_sidebar_enrichment(value)
    }

    pub fn done_chat_ids(&self) -> HashSet<String> {
        self.inner.settings.done_chat_ids().unwrap_or_default()
    }

    pub fn set_chat_done(&self, chat_id: &str, done: bool) -> AppResult<()> {
        self.inner.settings.set_chat_done(chat_id, done)
    }

    pub fn done_tray_height(&self) -> f32 {
        self.inner.settings.done_tray_height().unwrap_or(148.0)
    }

    pub fn set_done_tray_height(&self, height: f32) -> AppResult<()> {
        self.inner.settings.set_done_tray_height(height)
    }

    pub fn keep_in_tray(&self) -> bool {
        self.inner.settings.keep_in_tray().unwrap_or(true)
    }

    pub fn set_keep_in_tray(&self, enabled: bool) -> AppResult<bool> {
        self.inner.settings.set_keep_in_tray(enabled)
    }

    /// Returns distinct chat IDs with non-terminal turns across all projects (including inactive ones).
    pub fn active_turn_chat_ids(&self) -> Vec<String> {
        sage_workbench_store::active_turn_chat_ids(&self.inner.database).unwrap_or_default()
    }

    /// Ground-truth count of chats with an active non-terminal turn across all projects.
    pub fn active_turn_count(&self) -> usize {
        self.active_turn_chat_ids().len()
    }

    pub fn pinned_apps(&self, project_id: Option<&str>) -> Vec<PinnedAppRecord> {
        let path = self
            .inner
            .profile_dir
            .join(sage_workbench_store::PINNED_APPS_FILE_NAME);
        PinnedAppStore::open(&path)
            .list_for_project(project_id)
            .unwrap_or_default()
    }

    pub fn add_pinned_app(
        &self,
        title: &str,
        raw_url: &str,
        project_id: Option<&str>,
    ) -> AppResult<Vec<PinnedAppRecord>> {
        let (parsed, allowed_origin) =
            canonical_app_origin(raw_url).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let fallback_host = parsed.host_str().unwrap_or("app");
        let now = sage_core::time::now_millis();
        let path = self
            .inner
            .profile_dir
            .join(sage_workbench_store::PINNED_APPS_FILE_NAME);
        let store = PinnedAppStore::open(&path);
        let (scope, scoped_pid) = match project_id.filter(|s| !s.is_empty()) {
            Some(pid) => (PinnedAppScope::Project, Some(pid.to_owned())),
            None => (PinnedAppScope::Global, None),
        };
        let record = PinnedAppRecord {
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
        };
        store
            .insert(record)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        self.emit(BackendEvent::PinnedAppsChanged);
        store
            .list_for_project(project_id)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))
    }

    pub fn delete_pinned_app(
        &self,
        id: &str,
        project_id: Option<&str>,
    ) -> AppResult<Vec<PinnedAppRecord>> {
        let path = self
            .inner
            .profile_dir
            .join(sage_workbench_store::PINNED_APPS_FILE_NAME);
        let store = PinnedAppStore::open(&path);
        store
            .delete(id)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        self.emit(BackendEvent::PinnedAppsChanged);
        store
            .list_for_project(project_id)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))
    }

    /// Lists persisted GitHub pull requests linked to a chat.
    pub fn chat_pull_requests(&self, chat_id: &str) -> Vec<ChatPullRequest> {
        self.inner
            .settings
            .list_chat_pull_requests(chat_id)
            .unwrap_or_default()
    }

    /// Resolves newly discovered GitHub PR URLs for a chat in the background and persists them.
    pub fn sync_chat_pull_requests_async(&self, chat_id: String, urls: Vec<String>) {
        let mut refs = Vec::new();
        let mut seen = HashSet::new();
        for url in &urls {
            if let Some(pr_ref) = parse_github_pr_url(url)
                && seen.insert(pr_ref.url.clone())
            {
                refs.push(pr_ref);
                if refs.len() >= 8 {
                    break;
                }
            }
        }
        if refs.is_empty() {
            return;
        }
        let synced_urls: Vec<String> = refs.iter().map(|r| r.url.clone()).collect();
        let rt = self.clone();
        std::thread::Builder::new()
            .name("sage-pr-sync".into())
            .spawn(move || {
                for pr_ref in refs {
                    let resolved = resolve_github_pr(&pr_ref);
                    let _ = rt
                        .inner
                        .settings
                        .upsert_chat_pull_request(&chat_id, &resolved);
                }
                let prs = rt.chat_pull_requests(&chat_id);
                rt.emit(BackendEvent::ChatPullRequestsUpdated {
                    chat_id,
                    prs,
                    synced_urls,
                });
            })
            .ok();
    }
}
