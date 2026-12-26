//! Background quota probing across all admitted curated harnesses.
//!
//! Uses `BindingRegistry` metadata (`KNOWN_HARNESS_SPECS` -> `BindingRecord::probe_usage_outcome`)
//! without branching protocol behavior on harness names. Publishes each harness incrementally as
//! its probe finishes so fast harnesses never stall behind slower ones.

use std::collections::HashSet;
use std::sync::mpsc;

use sage_acp_core::{KNOWN_HARNESS_SPECS, KnownHarnessSpec};
use sage_acp_protocol::usage::UsageProbeOutcome;
use sage_core::error::AppResult;

use super::AcpService;
use sage_db::provider_usage::ProviderUsageSummary;

/// Why a provider quota probe was requested (`W4`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuotaProbeTrigger {
    /// Unsolicited startup/background discovery: never probes `usage_probe_on_demand_only` harnesses.
    Background,
    /// Explicit user trigger for a single harness (opening its usage menu or selecting it).
    OnDemand { harness_id: String },
    /// Explicit user refresh across all admitted harnesses (e.g. `/usage`).
    ManualRefresh,
}

/// Pure policy gate shared by `AcpService::probe_provider_quotas_with_trigger`:
/// never polls any harness while the app is unfocused, and never polls `usage_probe_on_demand_only`
/// harnesses (such as Antigravity) without an explicit user trigger (`W4`).
pub fn should_probe_harness_quota(
    spec: &KnownHarnessSpec,
    trigger: &QuotaProbeTrigger,
    app_focused: bool,
) -> bool {
    if !app_focused {
        return false;
    }
    match trigger {
        QuotaProbeTrigger::Background => !spec.usage_probe_on_demand_only,
        QuotaProbeTrigger::OnDemand { harness_id } => spec.id == harness_id,
        QuotaProbeTrigger::ManualRefresh => true,
    }
}

impl AcpService {
    /// Refreshes live session quotas and probes only the admitted harness bindings admitted by
    /// [`should_probe_harness_quota`] for `trigger` and current window focus state (`W4`).
    pub fn probe_provider_quotas_with_trigger(
        &self,
        trigger: &QuotaProbeTrigger,
    ) -> AppResult<ProviderUsageSummary> {
        let app_focused = !sage_acp_core::visibility::is_window_minimized();
        if !app_focused {
            return self.provider_usage();
        }
        let live_bindings: HashSet<String> = self.refresh_live_quotas();
        if !live_bindings.is_empty() {
            self.notify_quota_changed();
        }
        let registry = self.binding_registry();

        let targets: Vec<_> = KNOWN_HARNESS_SPECS
            .iter()
            .filter(|spec| should_probe_harness_quota(spec, trigger, app_focused))
            .filter_map(|spec| registry.for_harness(spec.id))
            .filter(|record| {
                record.admission_available() && !live_bindings.contains(record.binding_id())
            })
            .collect();

        if !targets.is_empty() {
            let expected = targets.len();
            let (tx, rx) = mpsc::sync_channel::<(&'static str, UsageProbeOutcome)>(expected.max(1));
            std::thread::scope(|scope| {
                for record in targets {
                    let tx = tx.clone();
                    let binding_id = record.binding_id();
                    scope.spawn(move || {
                        let _ = tx.send((binding_id, record.probe_usage_outcome()));
                    });
                }
                drop(tx);
                for _ in 0..expected {
                    let Ok((binding_id, outcome)) = rx.recv() else {
                        break;
                    };
                    match outcome {
                        UsageProbeOutcome::Limits(snapshot) => {
                            if self.record_probed_quota(binding_id, &snapshot) {
                                self.notify_quota_changed();
                            }
                        }
                        UsageProbeOutcome::Unavailable => {
                            self.clear_probed_quota(binding_id);
                            self.notify_quota_changed();
                        }
                        UsageProbeOutcome::TransientFailure => {}
                    }
                }
            });
        }

        self.provider_usage()
    }

    /// Reads any cached in-memory probed usage snapshots for harnesses not yet persisted in SQLite
    /// without re-stamping fresher stored timestamps, then returns the persisted summary.
    pub fn cached_provider_quotas(&self) -> AppResult<ProviderUsageSummary> {
        let summary = self.provider_usage()?;
        let stored: HashSet<&str> = summary
            .quotas
            .iter()
            .map(|q| q.harness_id.as_str())
            .collect();
        let registry = self.binding_registry();
        let mut updated = false;
        for spec in KNOWN_HARNESS_SPECS {
            if let Some(record) = registry.for_harness(spec.id)
                && !stored.contains(record.binding_id())
                && let Some(snapshot) = record.known_probed_usage()
            {
                updated |= self.record_probed_quota(record.binding_id(), &snapshot);
            }
        }
        if updated {
            self.provider_usage()
        } else {
            Ok(summary)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use sage_acp_protocol::usage::{UsageCell, UsageSnapshot, UsageWindow};
    use sage_db::provider_usage::{HarnessQuotaRecord, QuotaWindowInput};

    use super::super::usage::quota_observer;
    use crate::test_support::open_database;

    #[test]
    fn live_single_window_rate_limit_event_preserves_stored_weekly_and_scoped_windows() {
        let db = open_database(std::path::Path::new(":memory:")).unwrap();
        let now_ms = 1_700_000_000_000_i64;
        let stored = |label: Option<&str>, window_minutes, used_percent| QuotaWindowInput {
            label: label.map(str::to_owned),
            window_minutes,
            used_percent,
            resets_at_ms: Some(now_ms + 3_600_000),
        };
        db.provider_usage()
            .record_harness_quota(&HarnessQuotaRecord {
                harness_id: "claude-code-sdk".into(),
                plan: Some("max".into()),
                limit_reached: false,
                remaining_credits: None,
                updated_at_ms: now_ms,
                windows: vec![
                    stored(None, 300, 10.0),
                    stored(None, 10_080, 42.0),
                    stored(Some("Fable"), 10_080, 9.0),
                ],
            })
            .unwrap();

        let cell = UsageCell::default();
        let mut older = UsageSnapshot::default();
        older.set_plan("max");
        older.push(None, 3, Some(300), None);
        cell.replace(older);
        cell.set_observer(Some(quota_observer(
            db.clone(),
            "claude-code-sdk".into(),
            Arc::new(Mutex::new(None)),
        )));
        for (window_minutes, used_percent) in [(300, 27), (10_080, 48)] {
            cell.upsert_window(
                false,
                UsageWindow {
                    label: None,
                    used_percent,
                    window_minutes: Some(window_minutes),
                    resets_at: Some(now_ms / 1000 + 7200),
                },
            );
        }

        let quotas = db
            .provider_usage()
            .query_summary(now_ms + 1_000)
            .unwrap()
            .quotas;
        let claude = &quotas[0];
        assert_eq!(claude.plan.as_deref(), Some("max"));
        let mut windows: Vec<_> = claude
            .windows
            .iter()
            .map(|w| (w.window_minutes, w.label.as_deref(), w.used_percent as i64))
            .collect();
        windows.sort_unstable();
        assert_eq!(
            windows,
            [
                (300, None, 27),
                (10_080, None, 48),
                (10_080, Some("Fable"), 9)
            ]
        );
    }
}
