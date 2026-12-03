use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::Serialize;

use super::*;
use crate::acp::{
    goal::{NativeRpcIntent, NativeRpcRequest},
    projection::AcpChatPage,
    runtime::HostError,
};
use sage_acp_protocol::{
    scheduler::RuntimeOwner,
    usage::{UsageCell, UsageObserver, UsageSnapshot, UsageState},
};
use sage_core::error::AppResult;
use sage_db::provider_usage::{
    HarnessQuotaRecord, HarnessQuotaSummary, ProviderSpendSummary, ProviderUsageSummary,
    QuotaWindowInput, QuotaWindowSummary, SpendBudgetInput, SpendWindowTotals,
};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct QuotaWindowDto {
    pub label: Option<String>,
    pub window_minutes: i64,
    pub used_percent: f64,
    pub resets_at_ms: Option<i64>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HarnessQuotaDto {
    pub harness_id: String,
    pub plan: Option<String>,
    pub limit_reached: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_credits: Option<f64>,
    pub updated_at_ms: i64,
    pub windows: Vec<QuotaWindowDto>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SpendTotalsDto {
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub total_tokens: i64,
    pub cost_usd: f64,
    pub turn_count: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderSpendDto {
    pub provider_id: String,
    pub label: String,
    pub harnesses: Vec<String>,
    pub day: SpendTotalsDto,
    pub week: SpendTotalsDto,
    pub daily_usd_cap: Option<f64>,
    pub weekly_usd_cap: Option<f64>,
    pub last_recorded_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderUsageSummaryDto {
    pub quotas: Vec<HarnessQuotaDto>,
    pub providers: Vec<ProviderSpendDto>,
    pub updated_at_ms: i64,
}

fn current_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

fn windows_from_snapshot(snapshot: &UsageSnapshot) -> Vec<QuotaWindowInput> {
    // Preserve both primary unlabeled windows (e.g. 5-hour, weekly) and
    // model-scoped windows (e.g. Fable weekly, Sonnet weekly, Codex named
    // buckets), deduplicating by `(window_minutes, normalized_label)`.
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

pub(crate) fn quota_observer(database: Database, harness_id: String) -> UsageObserver {
    Arc::new(move |snapshot: &UsageSnapshot| {
        let windows = windows_from_snapshot(snapshot);
        if windows.is_empty()
            && !snapshot.limit_reached
            && snapshot.plan.is_none()
            && snapshot.remaining_credits.is_none()
        {
            return;
        }
        let now_ms = current_unix_ms();
        let record = HarnessQuotaRecord {
            harness_id: harness_id.clone(),
            plan: snapshot.plan.clone(),
            limit_reached: snapshot.limit_reached,
            remaining_credits: snapshot.remaining_credits,
            updated_at_ms: now_ms,
            windows,
        };
        if let Err(error) = database.provider_usage().record_harness_quota(&record) {
            tracing::warn!(%error, harness_id = harness_id.as_str(), "failed to persist harness quota snapshot");
        }
    })
}

fn map_totals(totals: SpendWindowTotals) -> SpendTotalsDto {
    SpendTotalsDto {
        input_tokens: totals.input_tokens,
        output_tokens: totals.output_tokens,
        cache_read_tokens: totals.cache_read_tokens,
        cache_write_tokens: totals.cache_write_tokens,
        total_tokens: totals.total_tokens,
        cost_usd: totals.cost_usd,
        turn_count: totals.turn_count,
    }
}

fn map_summary(summary: ProviderUsageSummary) -> ProviderUsageSummaryDto {
    ProviderUsageSummaryDto {
        quotas: summary
            .quotas
            .into_iter()
            .map(|q: HarnessQuotaSummary| HarnessQuotaDto {
                harness_id: q.harness_id,
                plan: q.plan,
                limit_reached: q.limit_reached,
                remaining_credits: q.remaining_credits,
                updated_at_ms: q.updated_at_ms,
                windows: q
                    .windows
                    .into_iter()
                    .map(|w: QuotaWindowSummary| QuotaWindowDto {
                        label: w.label,
                        window_minutes: w.window_minutes,
                        used_percent: w.used_percent,
                        resets_at_ms: w.resets_at_ms,
                        updated_at_ms: w.updated_at_ms,
                    })
                    .collect(),
            })
            .collect(),
        providers: summary
            .providers
            .into_iter()
            .map(|p: ProviderSpendSummary| ProviderSpendDto {
                provider_id: p.provider_id,
                label: p.label,
                harnesses: p.harnesses,
                day: map_totals(p.day),
                week: map_totals(p.week),
                daily_usd_cap: p.daily_usd_cap,
                weekly_usd_cap: p.weekly_usd_cap,
                last_recorded_at_ms: p.last_recorded_at_ms,
            })
            .collect(),
        updated_at_ms: summary.updated_at_ms,
    }
}

impl AcpService {
    #[cfg(test)]
    pub(crate) fn read_usage(&self, owner: RuntimeOwner) -> UsageState {
        self.read_usage_with_rpc(owner).0
    }

    /// Reads the session's [`UsageCell`] and reports whether the live runtime
    /// accepted an in-band `UsageRead` RPC (`false` when the binding uses
    /// out-of-band CLI quota probes instead of in-band RPC).
    pub(crate) fn read_usage_with_rpc(&self, owner: RuntimeOwner) -> (UsageState, bool) {
        let Some(lane) = self.lane_for(&owner) else {
            return (UsageState::Offline, false);
        };
        let Ok(host) = lane.runtime.for_owner(&owner) else {
            return (UsageState::Offline, false);
        };
        let Some(cell) = lane.runtime.usage.cell(&owner) else {
            return (UsageState::Unsupported, false);
        };
        let result = host.native_rpc(NativeRpcIntent {
            owner: owner.clone(),
            request: NativeRpcRequest::UsageRead,
        });
        let rpc_accepted = result.is_ok();
        if matches!(
            result,
            Err(HostError::Unavailable
                | HostError::Closed
                | HostError::DeliveryUnknown
                | HostError::RecoveryRequired)
        ) {
            self.retain_config_effect_recovery(owner, host);
        }
        (cell.state(), rpc_accepted)
    }

    pub(crate) fn session_binding_id(&self, owner: &RuntimeOwner) -> Option<String> {
        let conn = self.database.connection();
        conn.query_row(
            "SELECT binding_id FROM agent_sessions WHERE id = ?1",
            [owner.session_id.as_str()],
            |row| row.get::<_, String>(0),
        )
        .ok()
    }

    pub(crate) fn update_session_usage(
        &self,
        owner: &RuntimeOwner,
        snapshot: UsageSnapshot,
    ) -> Option<UsageState> {
        let cell = self.lane_for(owner)?.runtime.usage.cell(owner)?;
        cell.replace(snapshot);
        Some(cell.state())
    }

    pub(crate) fn record_probed_quota(&self, binding_id: &str, snapshot: &UsageSnapshot) -> bool {
        let windows = windows_from_snapshot(snapshot);
        if windows.is_empty()
            && !snapshot.limit_reached
            && snapshot.plan.is_none()
            && snapshot.remaining_credits.is_none()
        {
            return false;
        }
        let record = HarnessQuotaRecord {
            harness_id: binding_id.to_owned(),
            plan: snapshot.plan.clone(),
            limit_reached: snapshot.limit_reached,
            remaining_credits: snapshot.remaining_credits,
            updated_at_ms: current_unix_ms(),
            windows,
        };
        match self.database.provider_usage().record_harness_quota(&record) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, binding_id, "failed to persist probed harness quota");
                false
            }
        }
    }

    pub(crate) fn refresh_live_quotas(&self) -> std::collections::HashSet<String> {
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
        if targets.is_empty() {
            return std::collections::HashSet::new();
        }
        let mut active_targets = Vec::new();
        for (owner, cell, before) in targets {
            let (_, rpc_accepted) = self.read_usage_with_rpc(owner.clone());
            if rpc_accepted {
                active_targets.push((owner, cell, before));
            }
        }
        if active_targets.is_empty() {
            return std::collections::HashSet::new();
        }
        // `read_usage` dispatches the harness RPC asynchronously; wait briefly
        // (bounded to 1.5s) for replies so the quota observer persists fresh
        // multi-window snapshots (including model-scoped limits) before query.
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
        let mut refreshed = std::collections::HashSet::new();
        let conn = self.database.connection();
        for (owner, cell, _) in &active_targets {
            if !matches!(cell.state(), UsageState::Usage { .. }) {
                continue;
            }
            if let Ok(binding_id) = conn.query_row(
                "SELECT binding_id FROM agent_sessions WHERE id = ?1",
                [owner.session_id.as_str()],
                |row| row.get::<_, String>(0),
            ) {
                refreshed.insert(binding_id);
            }
        }
        refreshed
    }

    pub(crate) fn provider_usage(&self) -> AppResult<ProviderUsageSummaryDto> {
        let now_ms = current_unix_ms();
        match self.database.pinned_reader() {
            Ok(Some(reader)) => {
                let _ = self
                    .database
                    .provider_usage()
                    .backfill_from_sage_connection(&reader, now_ms);
            }
            Ok(None) => {
                let conn = self.database.connection();
                let _ = self
                    .database
                    .provider_usage()
                    .backfill_from_sage_connection(&conn, now_ms);
            }
            Err(_) => {}
        }
        self.database
            .provider_usage()
            .query_summary(now_ms)
            .map(map_summary)
    }

    pub(crate) fn set_provider_spend_budget(
        &self,
        provider_id: String,
        daily_usd_cap: Option<f64>,
        weekly_usd_cap: Option<f64>,
    ) -> AppResult<ProviderUsageSummaryDto> {
        let now_ms = current_unix_ms();
        self.database
            .provider_usage()
            .set_budget(&SpendBudgetInput {
                provider_id,
                daily_usd_cap,
                weekly_usd_cap,
                updated_at_ms: now_ms,
            })?;
        self.database
            .provider_usage()
            .query_summary(now_ms)
            .map(map_summary)
    }

    pub(super) fn compose_usage(&self, page: &mut AcpChatPage) {
        page.usage = self
            .current_usage_cell(page)
            .is_some_and(|cell| cell.supported());
    }

    fn current_usage_cell(&self, page: &AcpChatPage) -> Option<std::sync::Arc<UsageCell>> {
        let session = page
            .sessions
            .as_slice()
            .iter()
            .find(|session| Some(&session.id) == page.current_session_id.as_ref())?;
        let owner = RuntimeOwner {
            project_id: page.project_id.clone(),
            chat_id: page.chat_id.clone(),
            session_id: session.id.clone(),
            runtime_epoch: session.runtime_epoch?,
        };
        self.lane_for(&owner)?.runtime.usage.cell(&owner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_from_snapshot_preserves_primary_and_model_scoped_windows() {
        let mut snapshot = UsageSnapshot::default();
        snapshot.push(Some("Sonnet"), 72, Some(10_080), Some(1_800_000_000));
        snapshot.push(None, 35, Some(10_080), Some(1_800_000_000));
        snapshot.push(Some("Fable"), 9, Some(10_080), Some(1_800_000_000));
        snapshot.push(None, 18, Some(300), Some(1_799_000_000));

        let windows = windows_from_snapshot(&snapshot);
        assert_eq!(windows.len(), 4);
        assert_eq!(windows[0].label.as_deref(), Some("Sonnet"));
        assert_eq!(windows[0].used_percent, 72.0);
        assert_eq!(windows[1].label, None);
        assert_eq!(windows[1].used_percent, 35.0);
        assert_eq!(windows[2].label.as_deref(), Some("Fable"));
        assert_eq!(windows[2].used_percent, 9.0);
        assert_eq!(windows[3].window_minutes, 300);
        assert_eq!(windows[3].used_percent, 18.0);
    }

    #[test]
    fn quota_observer_persists_claude_and_codex_windows_including_model_scoped_buckets() {
        let store = sage_db::provider_usage::ProviderUsageStore::open_in_memory().unwrap();
        let mut snapshot = UsageSnapshot::default();
        snapshot.set_plan("max");
        snapshot.push(None, 14, Some(300), Some(1_799_000_000));
        snapshot.push(None, 28, Some(10_080), Some(1_800_000_000));
        snapshot.push(Some("Fable"), 9, Some(10_080), Some(1_800_000_000));
        snapshot.push(Some("Sonnet"), 61, Some(10_080), Some(1_800_000_000));
        let record = HarnessQuotaRecord {
            harness_id: "claude-code".to_owned(),
            plan: snapshot.plan.clone(),
            limit_reached: snapshot.limit_reached,
            remaining_credits: None,
            updated_at_ms: 1_700_000_000_000,
            windows: windows_from_snapshot(&snapshot),
        };
        store.record_harness_quota(&record).unwrap();

        let summary = store.query_summary(1_700_000_000_000).unwrap();
        let claude = summary
            .quotas
            .iter()
            .find(|q| q.harness_id == "claude-code")
            .expect("claude quota persisted");
        assert_eq!(claude.plan.as_deref(), Some("Max"));
        assert_eq!(claude.windows.len(), 4);
        assert_eq!(claude.windows[0].label, None);
        assert_eq!(claude.windows[0].window_minutes, 300);
        assert_eq!(claude.windows[1].label, None);
        assert_eq!(claude.windows[1].window_minutes, 10_080);
        assert_eq!(claude.windows[2].label.as_deref(), Some("Fable"));
        assert_eq!(claude.windows[3].label.as_deref(), Some("Sonnet"));
        assert_eq!(claude.windows[0].used_percent, 14.0);
        assert_eq!(claude.windows[1].window_minutes, 10_080);
        assert_eq!(claude.windows[1].used_percent, 28.0);
    }
}
