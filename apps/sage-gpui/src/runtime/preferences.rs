//! Persisted UI preferences (local device name, sidebar enrichment, done chats, tray height),
//! pinned browser apps, and linked GitHub pull request resolution for `BackendRuntime`.

use std::collections::HashSet;
use std::sync::Arc;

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

/// Bounded coalescing queue for provider quota probes (`T4`/`V1`).
/// Keeps at most one probe thread in flight and a bounded pending set of at most
/// `KNOWN_HARNESS_SPECS.len()` distinct `OnDemand` harness IDs plus optional `Background`
/// or `ManualRefresh`. Distinct `OnDemand` harnesses NEVER escalate to `ManualRefresh`, so
/// `usage_probe_on_demand_only` harnesses (Antigravity) are never probed unasked.
#[derive(Debug, Default)]
pub(super) struct QuotaProbeQueue {
    in_flight: bool,
    pending_manual: bool,
    pending_background: bool,
    pending_on_demand: Vec<String>,
}

impl QuotaProbeQueue {
    /// Admits `trigger`. Returns `Some(trigger)` when the caller should start the worker thread;
    /// returns `None` when a worker is already running and `trigger` has been queued in the
    /// bounded pending set.
    pub(super) fn enqueue(&mut self, trigger: QuotaProbeTrigger) -> Option<QuotaProbeTrigger> {
        if !self.in_flight {
            self.in_flight = true;
            return Some(trigger);
        }
        if self.pending_manual {
            return None;
        }
        match trigger {
            QuotaProbeTrigger::ManualRefresh => {
                self.pending_manual = true;
                self.pending_background = false;
                self.pending_on_demand.clear();
            }
            QuotaProbeTrigger::Background => {
                self.pending_background = true;
            }
            QuotaProbeTrigger::OnDemand { harness_id } => {
                if !self.pending_on_demand.contains(&harness_id)
                    && self.pending_on_demand.len() < sage_acp_core::KNOWN_HARNESS_SPECS.len()
                {
                    self.pending_on_demand.push(harness_id);
                }
            }
        }
        None
    }

    /// Called by the worker after each probe pass completes. Drains explicit `ManualRefresh`,
    /// then each queued `OnDemand` harness ID individually, then `Background`.
    pub(super) fn finish_and_take_next(&mut self) -> Option<QuotaProbeTrigger> {
        if self.pending_manual {
            self.pending_manual = false;
            return Some(QuotaProbeTrigger::ManualRefresh);
        }
        if !self.pending_on_demand.is_empty() {
            let harness_id = self.pending_on_demand.remove(0);
            return Some(QuotaProbeTrigger::OnDemand { harness_id });
        }
        if self.pending_background {
            self.pending_background = false;
            return Some(QuotaProbeTrigger::Background);
        }
        self.in_flight = false;
        None
    }

    fn reset(&mut self) {
        self.in_flight = false;
        self.pending_manual = false;
        self.pending_background = false;
        self.pending_on_demand.clear();
    }
}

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

    /// Probes real usage/quotas according to `trigger` and window focus state (`W4`/`V5`/`T4`).
    /// Never spawns any background probe while unfocused, queues at most one strongest-priority
    /// rerun if a probe is already in flight (never dropping user `OnDemand` requests during a
    /// startup `Background` probe), and skips `usage_probe_on_demand_only` harnesses on startup.
    pub fn spawn_quota_probe_with_trigger(&self, trigger: QuotaProbeTrigger) {
        if sage_acp_core::visibility::is_window_minimized() {
            if matches!(trigger, QuotaProbeTrigger::ManualRefresh) {
                self.emit(BackendEvent::QuotaProbeFinished {
                    summary: None,
                    error: Some("Window is minimized; usage refresh skipped.".into()),
                });
            }
            return;
        }
        let initial = {
            let mut q = self
                .inner
                .quota_probe_queue
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            q.enqueue(trigger)
        };
        let Some(initial) = initial else {
            return;
        };
        struct QueueGuard {
            inner: Arc<super::RuntimeInner>,
            disarmed: bool,
        }
        impl Drop for QueueGuard {
            fn drop(&mut self) {
                if !self.disarmed {
                    self.inner
                        .quota_probe_queue
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .reset();
                }
            }
        }
        let guard = QueueGuard {
            inner: self.inner.clone(),
            disarmed: false,
        };
        let rt = self.clone();
        let is_manual_initial = matches!(initial, QuotaProbeTrigger::ManualRefresh);
        let spawned = std::thread::Builder::new()
            .name("sage-quota-probe".into())
            .spawn(move || {
                let mut guard = guard;
                let mut current = initial;
                loop {
                    for h in rt.harness_definitions() {
                        rt.record_probed_commands(&h.id);
                    }
                    let is_manual = matches!(current, QuotaProbeTrigger::ManualRefresh);
                    let probe_res = rt.inner.acp.probe_provider_quotas_with_trigger(&current);
                    let next = rt
                        .inner
                        .quota_probe_queue
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .finish_and_take_next();
                    // P3-20: if a repeat `/usage` queued another manual run, keep the progress
                    // toast live until that newer manual run finishes instead of settling early.
                    let another_manual_follows =
                        matches!(next, Some(QuotaProbeTrigger::ManualRefresh));
                    match probe_res {
                        Ok(summary) => {
                            if is_manual && !another_manual_follows {
                                rt.emit(BackendEvent::QuotaProbeFinished {
                                    summary: Some(summary),
                                    error: None,
                                });
                            } else {
                                rt.emit(BackendEvent::QuotaUpdated(summary));
                            }
                        }
                        Err(err) => {
                            if is_manual && !another_manual_follows {
                                rt.emit(BackendEvent::QuotaProbeFinished {
                                    summary: None,
                                    error: Some(format!("Usage refresh failed: {err}")),
                                });
                            }
                        }
                    }
                    match next {
                        Some(next_trigger) => current = next_trigger,
                        None => {
                            guard.disarmed = true;
                            break;
                        }
                    }
                }
            });
        if spawned.is_err() && is_manual_initial {
            self.emit(BackendEvent::QuotaProbeFinished {
                summary: None,
                error: Some("Couldn't start usage refresh.".into()),
            });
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

    fn pinned_app_store(&self) -> AppResult<PinnedAppStore> {
        PinnedAppStore::open(
            &self
                .inner
                .profile_dir
                .join(sage_workbench_store::PINNED_APPS_FILE_NAME),
        )
        .map_err(|e| AppError::InvalidRequest(e.to_string()))
    }

    pub(crate) fn accept_pinned_apps_rev(&self, rev: u64) -> bool {
        let prev = self
            .inner
            .applied_pinned_apps_rev
            .fetch_max(rev, std::sync::atomic::Ordering::AcqRel);
        rev >= prev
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

    pub(crate) fn pinned_apps_with_rev(
        &self,
        project_id: Option<&str>,
    ) -> AppResult<(u64, Vec<PinnedAppRecord>)> {
        self.pinned_app_store()?
            .list_for_project(project_id)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))
    }

    pub fn pinned_apps(&self, project_id: Option<&str>) -> Vec<PinnedAppRecord> {
        self.pinned_apps_with_rev(project_id)
            .map(|(_, apps)| apps)
            .unwrap_or_default()
    }

    pub(crate) fn add_pinned_app_with_rev(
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

    pub fn add_pinned_app(
        &self,
        title: &str,
        raw_url: &str,
        project_id: Option<&str>,
    ) -> AppResult<Vec<PinnedAppRecord>> {
        self.add_pinned_app_with_rev(title, raw_url, project_id)
            .map(|(_, apps)| apps)
    }

    pub(crate) fn toggle_pinned_app_with_rev(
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

    pub fn toggle_pinned_app(
        &self,
        title: &str,
        raw_url: &str,
        project_id: Option<&str>,
    ) -> AppResult<(bool, Vec<PinnedAppRecord>)> {
        self.toggle_pinned_app_with_rev(title, raw_url, project_id)
            .map(|(pinned, _, apps)| (pinned, apps))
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
