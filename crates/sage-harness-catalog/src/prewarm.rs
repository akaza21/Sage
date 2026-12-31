//! Bounded, prioritized harness prewarming and cache-key fingerprinting (`#1436`).

use sage_acp_service::ProbePriority;
use sage_domain::harness::ModelOption;

use crate::HarnessCatalog;

/// Canonical cache fingerprint for persisted harness model/command listings (`#1436`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessProbeFingerprint {
    pub harness_id: String,
    pub executable: Option<String>,
    pub version: Option<String>,
    pub config_dir: Option<String>,
    pub scope_key: String,
}

impl HarnessCatalog {
    /// Returns the canonical probe fingerprint for `harness_id`, capturing its discovered binary,
    /// reported version, configured directory override, and binding scope/auth epoch.
    pub fn probe_fingerprint(&self, harness_id: &str) -> Option<HarnessProbeFingerprint> {
        let discovered = self.discovered(harness_id);
        let config_dir = self.registry.config_dir(harness_id);
        let executable = discovered
            .as_ref()
            .map(|h| h.executable.to_string_lossy().into_owned());
        let version = discovered.and_then(|h| h.version);
        let scope_key = self.registry.probe_scope_for(harness_id);
        if executable.is_none() && self.registry.for_harness(harness_id).is_none() {
            return None;
        }
        Some(HarnessProbeFingerprint {
            harness_id: harness_id.to_owned(),
            executable,
            version,
            config_dir,
            scope_key,
        })
    }

    /// Speculatively prewarms available harnesses in priority order (`preferred_harness_id` first),
    /// skipping `usage_probe_on_demand_only` harnesses and capping concurrent probes at
    /// `MAX_SPECULATIVE_PROBES` (2). Shares in-flight probes with concurrent `models()` calls.
    pub fn prewarm_available_harnesses<F>(
        &self,
        preferred_harness_id: Option<&str>,
        should_probe: impl Fn(&str, Option<&HarnessProbeFingerprint>) -> bool + Send + Sync,
        on_models: F,
    ) where
        F: Fn(&str, Vec<ModelOption>) + Send + Sync,
    {
        let available = self.available_harness_ids();
        if available.is_empty() {
            return;
        }
        self.registry
            .prewarm_ordered(&available, preferred_harness_id, |harness_id| {
                let fingerprint = self.probe_fingerprint(harness_id);
                if !should_probe(harness_id, fingerprint.as_ref()) {
                    return;
                }
                let priority = if preferred_harness_id == Some(harness_id) {
                    ProbePriority::Interactive
                } else {
                    ProbePriority::Speculative
                };
                if let Some(models) = self
                    .registry
                    .probe_launch_models(harness_id, priority, false)
                    && !models.is_empty()
                {
                    on_models(harness_id, models);
                }
            });
    }
}
