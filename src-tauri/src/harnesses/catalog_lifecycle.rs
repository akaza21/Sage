//! Construction of the catalog and the state it carries between commands:
//! discovery results, the rediscovery lock and the published-release check.

use std::sync::Arc;

use super::{DiscoveryState, HarnessCatalog, PublishedReleases};
use sage_acp_core::harness_discovery::InstalledHarness;
use sage_acp_service::service::registry::BindingRegistry;
use sage_binding_codex::{CodexHostPresence, observe_codex_host_presence};

#[cfg(test)]
use sage_binding_codex::CodexBindingRegistration;
#[cfg(all(test, windows, feature = "acp-fixture"))]
use sage_binding_codex::startup_codex_binding_registration;

impl HarnessCatalog {
    pub(crate) fn with_registry(registry: Arc<BindingRegistry>) -> Self {
        Self {
            registry,
            discovered: DiscoveryState::default(),
            published: PublishedReleases::default(),
            rediscovery: Arc::default(),
            #[cfg(test)]
            presence_override: None,
            #[cfg(all(windows, feature = "acp-fixture"))]
            characterization_available: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_codex_registration(codex: CodexBindingRegistration) -> Self {
        Self::with_registry(Arc::new(BindingRegistry::with_codex(codex)))
    }

    #[cfg(test)]
    pub(crate) fn with_codex_registration_and_presence(
        codex: CodexBindingRegistration,
        presence: CodexHostPresence,
    ) -> Self {
        Self {
            registry: Arc::new(BindingRegistry::with_codex(codex)),
            discovered: DiscoveryState::default(),
            published: PublishedReleases::default(),
            rediscovery: Arc::default(),
            presence_override: Some(presence),
            #[cfg(all(windows, feature = "acp-fixture"))]
            characterization_available: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn settled_for_test(self) -> Self {
        self.discovered.replace(Vec::new());
        self
    }

    pub(crate) fn refresh_codex_registration(
        &self,
    ) -> Result<(), sage_binding_codex::CodexAdmissionUnavailable> {
        self.registry.codex_admission().refresh().map(drop)
    }

    #[cfg_attr(not(test), allow(dead_code, reason = "used only by tests"))]
    pub(crate) fn apply_discovery(&self, discovered: Vec<InstalledHarness>) {
        self.discovered.apply(&self.registry, discovered);
    }

    pub(crate) fn apply_discovery_with_sources(
        &self,
        discovered: Vec<(
            InstalledHarness,
            sage_acp_core::harness_discovery::DiscoverySource,
        )>,
    ) {
        self.discovered
            .apply_with_sources(&self.registry, discovered);
    }

    /// Admits one harness whose probe answered while the others still run.
    pub(crate) fn apply_probed_with_source(
        &self,
        probed: &InstalledHarness,
        source: sage_acp_core::harness_discovery::DiscoverySource,
    ) {
        self.discovered
            .apply_probed_with_source(&self.registry, probed, source);
    }

    #[cfg_attr(not(test), allow(dead_code, reason = "used only by tests"))]
    pub(crate) fn apply_presence(&self, discovered: Vec<InstalledHarness>) {
        self.discovered.apply_presence(discovered);
    }

    pub(crate) fn apply_presence_with_sources(
        &self,
        discovered: Vec<(
            InstalledHarness,
            sage_acp_core::harness_discovery::DiscoverySource,
        )>,
    ) {
        self.discovered.apply_presence_with_sources(discovered);
    }

    pub(crate) fn apply_overrides(&self, config_dirs: std::collections::BTreeMap<String, String>) {
        self.registry.set_config_dirs(config_dirs);
    }

    /// Held while one discovery runs, so a refresh and the startup discovery
    /// never interleave and an earlier result never overwrites a later one.
    pub(crate) fn lock_rediscovery(&self) -> std::sync::MutexGuard<'_, ()> {
        self.rediscovery
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// `None` while a recent check covers them; otherwise the check's epoch.
    pub(crate) fn begin_update_check(&self, harness_ids: &[&'static str]) -> Option<u64> {
        self.published.begin_check(harness_ids)
    }

    pub(crate) fn finish_update_check(
        &self,
        epoch: u64,
        found: Option<Vec<crate::harness_discovery::PublishedRelease>>,
    ) {
        self.published.finish_check(epoch, found);
    }

    pub(crate) fn forget_published_releases(&self) {
        self.published.forget();
    }

    #[cfg(test)]
    pub(crate) fn codex_registration(&self) -> CodexBindingRegistration {
        self.registry.codex_admission().clone()
    }

    pub(crate) fn binding_registry(&self) -> &Arc<BindingRegistry> {
        &self.registry
    }

    #[cfg(all(test, windows, feature = "acp-fixture"))]
    pub(crate) fn with_characterization() -> Self {
        Self::with_registry_and_characterization(Arc::new(BindingRegistry::with_codex(
            startup_codex_binding_registration(),
        )))
    }

    #[cfg(all(windows, feature = "acp-fixture"))]
    pub(crate) fn with_registry_and_characterization(registry: Arc<BindingRegistry>) -> Self {
        Self {
            registry,
            discovered: DiscoveryState::default(),
            published: PublishedReleases::default(),
            rediscovery: Arc::default(),
            #[cfg(test)]
            presence_override: None,
            characterization_available: true,
        }
    }

    pub(super) fn observed_presence(&self) -> CodexHostPresence {
        #[cfg(test)]
        if let Some(presence) = self.presence_override {
            return presence;
        }
        observe_codex_host_presence()
    }

    pub(super) fn discovered(&self, harness_id: &str) -> Option<InstalledHarness> {
        self.discovered.find(harness_id)
    }

    pub(super) fn discovered_with_source(
        &self,
        harness_id: &str,
    ) -> Option<(
        InstalledHarness,
        Option<sage_acp_core::harness_discovery::DiscoverySource>,
    )> {
        self.discovered.find_with_source(harness_id)
    }
}
