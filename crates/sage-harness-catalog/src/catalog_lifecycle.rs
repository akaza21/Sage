//! Construction of the catalog and the state it carries between commands:
//! discovery results, the rediscovery lock, Claude CLI auth paths, and the
//! published-release check.

use sage_core::sync::lock;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use crate::{DiscoveryState, HarnessCatalog, PublishedRelease, PublishedReleases};
use sage_acp_core::{DiscoverySource, InstalledHarness};
use sage_acp_service::{BindingRegistry, CodexAdmissionRefusal, observe_codex_host_present};

impl HarnessCatalog {
    pub fn with_registry(registry: Arc<BindingRegistry>) -> Self {
        Self {
            registry,
            discovered: DiscoveryState::default(),
            published: PublishedReleases::default(),
            rediscovery: Arc::default(),
            revision: Arc::new(AtomicU64::new(1)),
            #[cfg(any(test, feature = "test-support"))]
            presence_override: None,
        }
    }

    /// Monotonic catalog revision bumped on every discovery, override, refresh, or release update.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn bump_revision(&self) -> u64 {
        self.revision.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub fn refresh_codex_registration(&self) -> Result<(), CodexAdmissionRefusal> {
        let result = self.registry.refresh_codex();
        self.bump_revision();
        result
    }

    pub fn apply_discovery_with_sources(
        &self,
        discovered: Vec<(InstalledHarness, DiscoverySource)>,
    ) {
        self.discovered
            .apply_with_sources(&self.registry, discovered);
        self.bump_revision();
    }

    /// Admits one harness whose probe answered while the others still run.
    pub fn apply_probed_with_source(&self, probed: &InstalledHarness, source: DiscoverySource) {
        self.discovered
            .apply_probed_with_source(&self.registry, probed, source);
        self.bump_revision();
    }

    pub fn apply_presence(&self, discovered: Vec<InstalledHarness>) {
        self.discovered.apply_presence(discovered);
        self.bump_revision();
    }

    pub fn apply_presence_with_sources(
        &self,
        discovered: Vec<(InstalledHarness, DiscoverySource)>,
    ) {
        self.discovered.apply_presence_with_sources(discovered);
        self.bump_revision();
    }

    pub fn apply_overrides(&self, config_dirs: std::collections::BTreeMap<String, String>) {
        self.registry.set_config_dirs(config_dirs);
        self.bump_revision();
    }

    /// Drops cached model/usage probe entries across every curated binding so a user-triggered
    /// Refresh immediately re-probes installed CLIs instead of serving stale negative results.
    pub fn invalidate_probe_caches(&self) {
        self.registry.invalidate_all_probe_caches();
        if !sage_process::desktop::runs_on_the_desktop()
            && let Some(record) = self.registry.for_harness("antigravity")
        {
            record.clear_recorded_sign_in();
        }
        self.bump_revision();
    }

    /// Held while one discovery runs, so a refresh and the startup discovery
    /// never interleave and an earlier result never overwrites a later one.
    pub fn lock_rediscovery(&self) -> std::sync::MutexGuard<'_, ()> {
        lock(&self.rediscovery)
    }

    /// `None` while a recent check covers them; otherwise the check's epoch.
    pub fn begin_update_check(&self, harness_ids: &[&'static str]) -> Option<u64> {
        self.published.begin_check(harness_ids)
    }

    pub fn finish_update_check(&self, epoch: u64, found: Option<Vec<PublishedRelease>>) {
        self.published.finish_check(epoch, found);
        self.bump_revision();
    }

    pub fn forget_published_releases(&self) {
        self.published.forget();
        self.bump_revision();
    }

    /// What a check begun at `epoch` asks before each npm lookup: the switch,
    /// read again each time, is on, and turning it off since (even back on)
    /// has not replaced the check's epoch.
    pub fn update_check_live<'a>(
        &'a self,
        epoch: u64,
        enabled: impl Fn() -> bool + 'a,
    ) -> impl Fn() -> bool + 'a {
        move || enabled() && self.published.check_current(epoch)
    }

    pub fn binding_registry(&self) -> &Arc<BindingRegistry> {
        &self.registry
    }

    pub fn claude_cli_path(&self) -> Option<PathBuf> {
        sage_acp_core::claude_sdk_executable(&self.discovered("claude-code")?.executable)
    }

    pub(crate) fn observed_codex_present(&self) -> bool {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(present) = self.presence_override {
            return present;
        }
        observe_codex_host_present()
    }

    pub(crate) fn discovered(&self, harness_id: &str) -> Option<InstalledHarness> {
        self.discovered.find(harness_id)
    }

    pub(crate) fn discovered_with_source(
        &self,
        harness_id: &str,
    ) -> Option<(InstalledHarness, Option<DiscoverySource>)> {
        self.discovered.find_with_source(harness_id)
    }
}
