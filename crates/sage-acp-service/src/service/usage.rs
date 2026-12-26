use std::sync::Arc;

use super::{AcpService, Database};
use sage_acp_core::NativeRpcRequest;
use sage_acp_protocol::{
    scheduler::RuntimeOwner,
    usage::{UsageCell, UsageObserver, UsageSnapshot, UsageState},
};
use sage_acp_store::AcpChatPage;
use sage_core::error::AppResult;
use sage_core::sync::lock;
use sage_db::provider_usage::{HarnessQuotaRecord, ProviderUsageSummary, QuotaWindowInput};

fn current_unix_ms() -> i64 {
    sage_core::time::now_millis()
}

fn windows_from_snapshot(snapshot: &UsageSnapshot) -> Vec<QuotaWindowInput> {
    let mut deduped: Vec<QuotaWindowInput> = Vec::new();
    for win in &snapshot.windows {
        let Some(minutes) = win.window_minutes else {
            continue;
        };
        let window_minutes = i64::from(minutes);
        let label = win
            .label
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let input = QuotaWindowInput {
            label: label.clone(),
            window_minutes,
            used_percent: f64::from(win.used_percent),
            resets_at_ms: win.resets_at.map(|secs| secs.saturating_mul(1_000)),
        };
        if let Some(existing) = deduped
            .iter_mut()
            .find(|existing| existing.window_minutes == window_minutes && existing.label == label)
        {
            *existing = input;
            continue;
        }
        deduped.push(input);
    }
    deduped
}

fn persist_quota_snapshot(
    database: &Database,
    harness_id: &str,
    snapshot: &UsageSnapshot,
    incremental: bool,
) -> bool {
    let windows = windows_from_snapshot(snapshot);
    if windows.is_empty()
        && !snapshot.limit_reached
        && snapshot.plan.is_none()
        && snapshot.remaining_credits.is_none()
    {
        return false;
    }
    let now_ms = current_unix_ms();
    let res = if incremental
        && !windows.is_empty()
        && snapshot.plan.is_none()
        && snapshot.remaining_credits.is_none()
    {
        windows.iter().try_for_each(|window| {
            database.provider_usage().merge_quota_window(
                harness_id,
                None,
                snapshot.limit_reached,
                window,
                now_ms,
            )
        })
    } else {
        let record = HarnessQuotaRecord {
            harness_id: harness_id.to_owned(),
            plan: snapshot.plan.clone(),
            limit_reached: snapshot.limit_reached,
            remaining_credits: snapshot.remaining_credits,
            updated_at_ms: now_ms,
            windows,
        };
        database.provider_usage().record_harness_quota(&record)
    };
    match res {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(%error, harness_id, "failed to persist harness quota snapshot");
            false
        }
    }
}

pub(crate) type QuotaChangedSlot = Arc<std::sync::Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>;

pub(crate) fn quota_observer(
    database: Database,
    harness_id: String,
    quota_changed: QuotaChangedSlot,
) -> UsageObserver {
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
    let last_notify = Arc::new(AtomicI64::new(0));
    let trailing_armed = Arc::new(AtomicBool::new(false));
    Arc::new(move |snapshot: &UsageSnapshot| {
        if !persist_quota_snapshot(&database, &harness_id, snapshot, true) {
            return;
        }
        let now = current_unix_ms();
        let prev = last_notify.load(Ordering::Relaxed);
        if now.saturating_sub(prev) >= 250
            && last_notify
                .compare_exchange(prev, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            fire_quota_changed(&quota_changed);
        } else if !trailing_armed.swap(true, Ordering::AcqRel) {
            let slot = Arc::clone(&quota_changed);
            let last = Arc::clone(&last_notify);
            let armed = Arc::clone(&trailing_armed);
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(260));
                armed.store(false, Ordering::Release);
                last.store(current_unix_ms(), Ordering::Relaxed);
                fire_quota_changed(&slot);
            });
        }
    })
}

fn fire_quota_changed(slot: &QuotaChangedSlot) {
    if let Some(cb) = sage_core::sync::lock(slot).clone() {
        cb();
    }
}

impl AcpService {
    #[cfg(any(test, feature = "test-support"))]
    pub fn read_usage(&self, owner: RuntimeOwner) -> UsageState {
        self.read_usage_with_rpc(owner).0
    }

    pub fn read_usage_with_rpc(&self, owner: RuntimeOwner) -> (UsageState, bool) {
        let Some(lane) = self.lane_for(&owner) else {
            return (UsageState::Offline, false);
        };
        let Ok(host) = lane.runtime.for_owner(&owner) else {
            return (UsageState::Offline, false);
        };
        let Some(cell) = lane.runtime.usage.cell(&owner) else {
            return (UsageState::Unsupported, false);
        };
        let accepted = self
            .native_rpc(&owner, &host, NativeRpcRequest::UsageRead, true)
            .is_ok();
        (cell.state(), accepted)
    }

    pub fn set_quota_changed_listener(&self, listener: Arc<dyn Fn() + Send + Sync>) {
        *lock(&self.quota_changed) = Some(listener);
    }

    pub(super) fn notify_quota_changed(&self) {
        fire_quota_changed(&self.quota_changed);
    }

    pub fn record_probed_quota(&self, binding_id: &str, snapshot: &UsageSnapshot) -> bool {
        persist_quota_snapshot(&self.database, binding_id, snapshot, false)
    }

    pub fn clear_probed_quota(&self, binding_id: &str) {
        if let Err(error) = self
            .database
            .provider_usage()
            .clear_harness_quota(binding_id)
        {
            tracing::warn!(%error, binding_id, "failed to clear stale harness quota");
        }
    }

    pub fn refresh_live_quotas(&self) -> std::collections::HashSet<String> {
        let targets: Vec<_> = self
            .lanes()
            .filter_map(|lane| {
                let owner = lane.scheduler.active()?.tree;
                let cell = lane.runtime.usage.cell(&owner)?;
                cell.supported().then(|| {
                    let before = cell.state();
                    (owner, cell, before)
                })
            })
            .collect();
        let active_targets: Vec<_> = targets
            .into_iter()
            .filter(|(owner, ..)| self.read_usage_with_rpc(owner.clone()).1)
            .collect();
        if active_targets.is_empty() {
            return std::collections::HashSet::new();
        }
        let any_empty = active_targets
            .iter()
            .any(|(_, _, before)| !matches!(before, UsageState::Usage { .. }));
        let wait_ms = if any_empty { 1_500 } else { 400 };
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(wait_ms);
        while std::time::Instant::now() < deadline {
            let all_ready = active_targets.iter().all(|(_, cell, before)| {
                let current = cell.state();
                matches!(current, UsageState::Usage { .. })
                    && (!matches!(before, UsageState::Usage { .. }) || current != *before)
            });
            if all_ready {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let ready_sessions = active_targets
            .iter()
            .filter(|(_, cell, _)| matches!(cell.state(), UsageState::Usage { .. }))
            .map(|(owner, _, _)| owner.session_id.as_str());
        sage_acp_store::session_binding_ids(&self.database, ready_sessions)
            .into_values()
            .collect()
    }

    pub fn provider_usage(&self) -> AppResult<ProviderUsageSummary> {
        let now_ms = current_unix_ms();
        self.database.backfill_provider_usage(now_ms);
        self.database.provider_usage().query_summary(now_ms)
    }

    pub(super) fn compose_usage(&self, page: &mut AcpChatPage) {
        page.usage = self
            .current_usage_cell(page)
            .is_some_and(|cell| cell.supported());
    }

    fn current_usage_cell(&self, page: &AcpChatPage) -> Option<std::sync::Arc<UsageCell>> {
        let owner = page.current_owner()?;
        self.lane_for(&owner)?.runtime.usage.cell(&owner)
    }
}
