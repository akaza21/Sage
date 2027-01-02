//! Single-flight and short-TTL coordination for BindingRegistry model and command probes (`#1436`).

use std::sync::{Arc, atomic::Ordering};

use sage_acp_core::AvailableCommand;
use sage_domain::harness::ModelOption;

use super::BindingRegistry;
use crate::service::probe_gate::{
    DEFAULT_PROBE_CACHE_TTL, HarnessProbeKey, MAX_SPECULATIVE_PROBES, ProbeCoordinator,
    ProbeCoordinatorStats, ProbeKind, ProbePriority,
};

pub(super) struct RegistryProbes {
    pub(super) models: Arc<ProbeCoordinator<Option<Vec<ModelOption>>>>,
    pub(super) commands: Arc<ProbeCoordinator<Option<Vec<AvailableCommand>>>>,
    pub(super) auth_epoch: std::sync::atomic::AtomicU64,
}

impl Default for RegistryProbes {
    fn default() -> Self {
        Self {
            models: Arc::new(ProbeCoordinator::new(
                DEFAULT_PROBE_CACHE_TTL,
                MAX_SPECULATIVE_PROBES,
            )),
            commands: Arc::new(ProbeCoordinator::new(
                DEFAULT_PROBE_CACHE_TTL,
                MAX_SPECULATIVE_PROBES,
            )),
            auth_epoch: std::sync::atomic::AtomicU64::new(1),
        }
    }
}

impl BindingRegistry {
    /// Canonical probe scope key capturing binding digest/version, config_dir, and auth epoch.
    pub fn probe_scope_for(&self, harness_id: &str) -> String {
        let identity = self.for_harness(harness_id).map_or_else(
            || "unknown".to_owned(),
            |record| record.probe_identity_tag(),
        );
        let config_dir = self.config_dir(harness_id).unwrap_or_default();
        let auth_epoch = self.probes.auth_epoch.load(Ordering::Acquire);
        format!("{identity}|cfg={config_dir}|auth={auth_epoch}")
    }

    /// Single-flight + short-TTL cached model probe for `harness_id`, respecting speculative
    /// concurrency bounds while never starving `ProbePriority::Interactive` callers.
    pub fn probe_launch_models(
        &self,
        harness_id: &str,
        priority: ProbePriority,
        force_refresh: bool,
    ) -> Option<Vec<ModelOption>> {
        let record = self.for_harness(harness_id)?;
        let key = HarnessProbeKey::new(
            harness_id,
            ProbeKind::Models,
            self.probe_scope_for(harness_id),
        );
        self.probes
            .models
            .run_or_join(
                key,
                priority,
                force_refresh,
                |models| models.as_ref().is_some_and(|list| !list.is_empty()),
                || record.launch_models(true),
            )
            .flatten()
    }

    /// Single-flight + short-TTL cached slash-command probe for `harness_id`.
    pub fn probe_commands(
        &self,
        harness_id: &str,
        priority: ProbePriority,
        force_refresh: bool,
    ) -> Option<Vec<AvailableCommand>> {
        let record = self.for_harness(harness_id)?;
        let key = HarnessProbeKey::new(
            harness_id,
            ProbeKind::Commands,
            self.probe_scope_for(harness_id),
        );
        self.probes
            .commands
            .run_or_join(
                key,
                priority,
                force_refresh,
                |commands| commands.as_ref().is_some_and(|list| !list.is_empty()),
                || record.probed_commands(),
            )
            .flatten()
    }

    /// Runs bounded speculative prewarming in priority order (preferred harness first).
    pub fn prewarm_ordered<F>(
        &self,
        harness_ids: &[String],
        preferred_harness_id: Option<&str>,
        probe: F,
    ) where
        F: Fn(&str) + Send + Sync,
    {
        self.probes
            .models
            .prewarm_ordered(harness_ids, preferred_harness_id, probe);
    }

    /// Invalidates cached model/command probes for `harness_id` and bumps auth epoch.
    pub fn note_auth_changed(&self, harness_id: &str) {
        self.probes.auth_epoch.fetch_add(1, Ordering::AcqRel);
        self.probes.models.invalidate_harness(harness_id);
        self.probes.commands.invalidate_harness(harness_id);
    }

    /// Cancels and stops pending probe waiters during service shutdown (`#1443`).
    pub fn shutdown_probes(&self) {
        self.probes.models.shutdown();
        self.probes.commands.shutdown();
    }

    pub fn model_probe_stats(&self) -> ProbeCoordinatorStats {
        self.probes.models.stats()
    }

    pub fn command_probe_stats(&self) -> ProbeCoordinatorStats {
        self.probes.commands.stats()
    }

    pub(super) fn invalidate_registry_probe_caches(&self) {
        self.probes.auth_epoch.fetch_add(1, Ordering::AcqRel);
        self.probes.models.invalidate_all();
        self.probes.commands.invalidate_all();
    }

    pub(super) fn invalidate_harness_probe_cache(&self, harness_id: &str) {
        self.probes.models.invalidate_harness(harness_id);
        self.probes.commands.invalidate_harness(harness_id);
    }
}
