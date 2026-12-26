//! Bounded coalescing queue for provider quota probes.

use std::sync::Arc;

use sage_acp_service::{ProviderUsageSummaryDto, QuotaProbeTrigger};
use sage_host_protocol::event::{HostEvent, ProviderUsageSummaryDto as WireUsageSummaryDto};

use crate::local_engine::{EngineInner, LocalHostEngine};

pub(crate) fn usage_to_wire(dto: ProviderUsageSummaryDto) -> Option<WireUsageSummaryDto> {
    let val = serde_json::to_value(dto).ok()?;
    serde_json::from_value(val).ok()
}

impl LocalHostEngine {
    pub fn provider_usage(&self) -> Option<ProviderUsageSummaryDto> {
        self.inner.acp.cached_provider_quotas().ok()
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
                    for h in engine.harness_definitions() {
                        engine.record_probed_commands(&h.id);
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
        let _ = self
            .inner
            .harnesses
            .record_probed_commands(self.settings(), harness_id);
    }
}
