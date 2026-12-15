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

/// Bounded single-slot coalescing queue for provider quota probes (`T4`).
/// Keeps at most one probe thread in flight and one pending rerun slot carrying the strongest
/// trigger so an explicit `OnDemand` or `ManualRefresh` arriving during a startup `Background`
/// probe is NEVER silently dropped.
#[derive(Debug, Default)]
pub struct QuotaProbeQueue {
    in_flight: bool,
    pending: Option<QuotaProbeTrigger>,
}

fn merge_quota_triggers(
    existing: Option<QuotaProbeTrigger>,
    incoming: QuotaProbeTrigger,
) -> QuotaProbeTrigger {
    match (existing, incoming) {
        (None, next) => next,
        (Some(QuotaProbeTrigger::ManualRefresh), _) | (_, QuotaProbeTrigger::ManualRefresh) => {
            QuotaProbeTrigger::ManualRefresh
        }
        (
            Some(QuotaProbeTrigger::OnDemand { harness_id: a }),
            QuotaProbeTrigger::OnDemand { harness_id: b },
        ) => {
            if a == b {
                QuotaProbeTrigger::OnDemand { harness_id: a }
            } else {
                QuotaProbeTrigger::ManualRefresh
            }
        }
        (Some(on_demand @ QuotaProbeTrigger::OnDemand { .. }), QuotaProbeTrigger::Background)
        | (Some(QuotaProbeTrigger::Background), on_demand @ QuotaProbeTrigger::OnDemand { .. }) => {
            on_demand
        }
        (Some(QuotaProbeTrigger::Background), QuotaProbeTrigger::Background) => {
            QuotaProbeTrigger::Background
        }
    }
}

impl QuotaProbeQueue {
    /// Admits `trigger`. Returns `Some(trigger)` when the caller should start the worker thread;
    /// returns `None` when a worker is already running and `trigger` has been merged into the
    /// bounded rerun slot.
    pub fn enqueue(&mut self, trigger: QuotaProbeTrigger) -> Option<QuotaProbeTrigger> {
        if !self.in_flight {
            self.in_flight = true;
            Some(trigger)
        } else {
            self.pending = Some(merge_quota_triggers(self.pending.take(), trigger));
            None
        }
    }

    /// Called by the worker after each probe pass completes. Returns `Some(next)` if a rerun was
    /// requested while running; otherwise clears `in_flight` and returns `None`.
    pub fn finish_and_take_next(&mut self) -> Option<QuotaProbeTrigger> {
        if let Some(next) = self.pending.take() {
            Some(next)
        } else {
            self.in_flight = false;
            None
        }
    }

    fn reset(&mut self) {
        self.in_flight = false;
        self.pending = None;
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
        struct QueueGuard(Arc<super::RuntimeInner>);
        impl Drop for QueueGuard {
            fn drop(&mut self) {
                self.0
                    .quota_probe_queue
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .reset();
            }
        }
        let guard = QueueGuard(self.inner.clone());
        let rt = self.clone();
        let _ = std::thread::Builder::new()
            .name("sage-quota-probe".into())
            .spawn(move || {
                let _guard = guard;
                let mut current = initial;
                loop {
                    for h in rt.harness_definitions() {
                        rt.record_probed_commands(&h.id);
                    }
                    if let Ok(summary) = rt.inner.acp.probe_provider_quotas_with_trigger(&current) {
                        rt.emit(BackendEvent::QuotaUpdated(summary));
                    }
                    let next = rt
                        .inner
                        .quota_probe_queue
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .finish_and_take_next();
                    match next {
                        Some(next_trigger) => current = next_trigger,
                        None => {
                            std::mem::forget(_guard);
                            break;
                        }
                    }
                }
            });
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
