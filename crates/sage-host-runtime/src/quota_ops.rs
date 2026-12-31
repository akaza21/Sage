//! Bounded coalescing queue for provider quota probes (`#1436`).

use std::sync::Arc;
use std::time::Duration;

use sage_acp_service::QuotaProbeTrigger;
use sage_db::provider_usage::{ProviderUsageSummary, SpendWindowTotals};
use sage_host_protocol::event::{
    HarnessQuotaDto, HostEvent, ProviderSpendDto, ProviderUsageSummaryDto as WireUsageSummaryDto,
    QuotaWindowDto, SpendTotalsDto,
};

use crate::local_engine::{EngineInner, LocalHostEngine};

fn spend_to_wire(t: SpendWindowTotals) -> SpendTotalsDto {
    SpendTotalsDto {
        input_tokens: t.input_tokens,
        output_tokens: t.output_tokens,
        cache_read_tokens: t.cache_read_tokens,
        cache_write_tokens: t.cache_write_tokens,
        total_tokens: t.total_tokens,
        cost_usd: t.cost_usd,
        turn_count: t.turn_count,
    }
}

pub(crate) fn usage_to_wire(dto: ProviderUsageSummary) -> Option<WireUsageSummaryDto> {
    Some(WireUsageSummaryDto {
        quotas: dto
            .quotas
            .into_iter()
            .map(|q| HarnessQuotaDto {
                harness_id: q.harness_id,
                plan: q.plan,
                limit_reached: q.limit_reached,
                remaining_credits: q.remaining_credits,
                updated_at_ms: q.updated_at_ms,
                windows: q
                    .windows
                    .into_iter()
                    .map(|w| QuotaWindowDto {
                        label: w.label,
                        window_minutes: w.window_minutes,
                        used_percent: w.used_percent,
                        resets_at_ms: w.resets_at_ms,
                        updated_at_ms: w.updated_at_ms,
                    })
                    .collect(),
            })
            .collect(),
        providers: dto
            .providers
            .into_iter()
            .map(|p| ProviderSpendDto {
                provider_id: p.provider_id,
                label: p.label,
                harnesses: p.harnesses,
                day: spend_to_wire(p.day),
                week: spend_to_wire(p.week),
                daily_usd_cap: p.daily_usd_cap,
                weekly_usd_cap: p.weekly_usd_cap,
                last_recorded_at_ms: p.last_recorded_at_ms,
            })
            .collect(),
        updated_at_ms: dto.updated_at_ms,
    })
}

impl LocalHostEngine {
    pub fn provider_usage(&self) -> Option<ProviderUsageSummary> {
        self.inner.acp.cached_provider_quotas().ok()
    }

    pub fn set_quota_probe_freshness_ttl(&self, ttl: Duration) {
        self.inner.acp.set_quota_probe_freshness_ttl(ttl);
    }

    pub fn invalidate_quota_probe_cache(&self, harness_id: Option<&str>) {
        self.inner.acp.invalidate_quota_probe_cache(harness_id);
    }

    pub fn spawn_quota_probe(&self) {
        self.spawn_quota_probe_with_trigger(QuotaProbeTrigger::ManualRefresh);
    }

    pub fn spawn_quota_probe_with_trigger(&self, trigger: QuotaProbeTrigger) {
        if sage_acp_core::visibility::is_window_minimized() {
            if matches!(trigger, QuotaProbeTrigger::ManualRefresh) {
                self.emit(HostEvent::QuotaProbeFinished {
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
            inner: Arc<EngineInner>,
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
            inner: Arc::clone(&self.inner),
            disarmed: false,
        };
        let engine = self.clone();
        let is_manual_initial = matches!(initial, QuotaProbeTrigger::ManualRefresh);
        let spawned = std::thread::Builder::new()
            .name("sage-quota-probe".into())
            .spawn(move || {
                let mut guard = guard;
                let mut current = initial;
                loop {
                    // Only record probed commands for targeted/manual probes instead of
                    // re-probing every harness unconditionally on each background tick (#1436).
                    let mut commands_changed = false;
                    match &current {
                        QuotaProbeTrigger::OnDemand { harness_id } => {
                            commands_changed |= engine.record_probed_commands_changed(harness_id);
                        }
                        QuotaProbeTrigger::ManualRefresh => {
                            for hid in engine.inner.harnesses.available_harness_ids() {
                                commands_changed |= engine.record_probed_commands_changed(&hid);
                            }
                        }
                        QuotaProbeTrigger::Background => {}
                    }
                    if commands_changed {
                        engine.emit(HostEvent::CommandsChanged);
                    }
                    let is_manual = matches!(current, QuotaProbeTrigger::ManualRefresh);
                    let probe_res = engine
                        .inner
                        .acp
                        .probe_provider_quotas_with_trigger(&current);
                    let next = engine
                        .inner
                        .quota_probe_queue
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .finish_and_take_next();
                    let another_manual_follows =
                        matches!(next, Some(QuotaProbeTrigger::ManualRefresh));
                    match probe_res {
                        Ok(summary) => {
                            if let Some(wire) = usage_to_wire(summary) {
                                if is_manual && !another_manual_follows {
                                    engine.emit(HostEvent::QuotaProbeFinished {
                                        summary: Some(wire),
                                        error: None,
                                    });
                                } else {
                                    engine.emit(HostEvent::QuotaUpdated(wire));
                                }
                            }
                        }
                        Err(err) => {
                            if is_manual && !another_manual_follows {
                                engine.emit(HostEvent::QuotaProbeFinished {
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
            self.emit(HostEvent::QuotaProbeFinished {
                summary: None,
                error: Some("Couldn't start usage refresh.".into()),
            });
        }
    }

    pub fn record_probed_commands(&self, harness_id: &str) {
        let _ = self.record_probed_commands_changed(harness_id);
    }

    pub(crate) fn record_probed_commands_changed(&self, harness_id: &str) -> bool {
        self.inner
            .harnesses
            .record_probed_commands(self.settings(), harness_id)
    }
}
