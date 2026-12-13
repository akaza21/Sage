//! Construction of the catalog and the state it carries between commands:
//! discovery results, the rediscovery lock, Claude CLI auth paths, and the
//! published-release check.

use std::{ffi::OsString, path::PathBuf, sync::Arc};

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
            #[cfg(any(test, feature = "test-support"))]
            presence_override: None,
            #[cfg(all(windows, feature = "fixture"))]
            characterization_available: false,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn with_registry_and_codex_present(
        registry: Arc<BindingRegistry>,
        codex_present: bool,
    ) -> Self {
        Self {
            registry,
            discovered: DiscoveryState::default(),
            published: PublishedReleases::default(),
            rediscovery: Arc::default(),
            presence_override: Some(codex_present),
            #[cfg(all(windows, feature = "fixture"))]
            characterization_available: false,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn settled_for_test(self) -> Self {
        self.discovered.replace(Vec::new());
        self
    }

    pub fn refresh_codex_registration(&self) -> Result<(), CodexAdmissionRefusal> {
        self.registry.refresh_codex()
    }

    pub fn apply_discovery_with_sources(
        &self,
        discovered: Vec<(InstalledHarness, DiscoverySource)>,
    ) {
        self.discovered
            .apply_with_sources(&self.registry, discovered);
    }

    /// Admits one harness whose probe answered while the others still run.
    pub fn apply_probed_with_source(&self, probed: &InstalledHarness, source: DiscoverySource) {
        self.discovered
            .apply_probed_with_source(&self.registry, probed, source);
    }

    pub fn apply_presence(&self, discovered: Vec<InstalledHarness>) {
        self.discovered.apply_presence(discovered);
    }

    pub fn apply_presence_with_sources(
        &self,
        discovered: Vec<(InstalledHarness, DiscoverySource)>,
    ) {
        self.discovered.apply_presence_with_sources(discovered);
    }

    pub fn apply_overrides(&self, config_dirs: std::collections::BTreeMap<String, String>) {
        self.registry.set_config_dirs(config_dirs);
    }

    /// Drops cached model/usage probe entries across every curated binding so a user-triggered
    /// Refresh immediately re-probes installed CLIs instead of serving stale negative results.
    pub fn invalidate_probe_caches(&self) {
        self.registry.invalidate_all_probe_caches();
    }

    /// Held while one discovery runs, so a refresh and the startup discovery
    /// never interleave and an earlier result never overwrites a later one.
    pub fn lock_rediscovery(&self) -> std::sync::MutexGuard<'_, ()> {
        self.rediscovery
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// `None` while a recent check covers them; otherwise the check's epoch.
    pub fn begin_update_check(&self, harness_ids: &[&'static str]) -> Option<u64> {
        self.published.begin_check(harness_ids)
    }

    pub fn finish_update_check(&self, epoch: u64, found: Option<Vec<PublishedRelease>>) {
        self.published.finish_check(epoch, found);
    }

    pub fn forget_published_releases(&self) {
        self.published.forget();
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
        let discovered = self.discovered("claude-code")?;
        #[cfg(unix)]
        {
            sage_acp_core::claude_sdk_executable(&discovered.executable)
        }
        #[cfg(not(unix))]
        {
            crate::claude_auth::native_claude_executable(&discovered.executable)
        }
    }

    pub fn claude_auth_environment(&self) -> Option<Vec<(OsString, OsString)>> {
        self.registry.claude_auth_environment()
    }

    #[cfg(all(windows, feature = "fixture"))]
    pub fn with_registry_and_characterization(registry: Arc<BindingRegistry>) -> Self {
        Self {
            registry,
            discovered: DiscoveryState::default(),
            published: PublishedReleases::default(),
            rediscovery: Arc::default(),
            #[cfg(any(test, feature = "test-support"))]
            presence_override: None,
            characterization_available: true,
        }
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
