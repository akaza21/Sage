use std::sync::{Arc, RwLock};

use sage_acp_core::{DiscoverySource, InstalledHarness};
use sage_acp_service::BindingRegistry;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Phase {
    #[default]
    Pending,
    Present,
    Discovered,
}

#[derive(Debug, Default)]
struct DiscoveryProgress {
    phase: Phase,
    found: Vec<(InstalledHarness, DiscoverySource)>,
    /// The present harnesses this discovery has already admitted; each is
    /// admitted once, as soon as its own probe answers.
    admitted: Vec<&'static str>,
}

impl DiscoveryProgress {
    fn find(&self, harness_id: &str) -> Option<&(InstalledHarness, DiscoverySource)> {
        self.found.iter().find(|(known, _)| known.id == harness_id)
    }
}

#[derive(Debug, Default, Clone)]
pub(crate) struct DiscoveryState(Arc<RwLock<DiscoveryProgress>>);

/// The curated harnesses discovery admits; one absent from a discovery is
/// admitted as absent when it settles.
const DISCOVERED_HARNESSES: [&str; 5] = ["codex", "claude-code", "opencode", "antigravity", "pi"];

fn admit(registry: &BindingRegistry, id: &str, discovered: Option<&InstalledHarness>) {
    match id {
        "codex" => registry.admit_discovered_codex(discovered),
        "claude-code" => registry.claude_sdk_admission().apply_discovery(discovered),
        "opencode" => registry.opencode_admission().apply_discovery(discovered),
        "antigravity" => registry.antigravity_admission().apply_discovery(discovered),
        "pi" => registry
            .pi_admission()
            .apply_discovery(if let Some(candidate) = discovered {
                sage_acp_core::discover_pi_launch_near(Some(&candidate.executable))
            } else {
                sage_acp_core::PiLaunchDiscovery::Absent
            }),
        _ => {}
    }
}

impl DiscoveryState {
    fn write(&self) -> std::sync::RwLockWriteGuard<'_, DiscoveryProgress> {
        self.0.write().expect("harness discovery lock poisoned")
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, DiscoveryProgress> {
        self.0.read().expect("harness discovery lock poisoned")
    }

    /// A rediscovery keeps the last full result until it finishes.
    pub(crate) fn apply_presence(&self, discovered: Vec<InstalledHarness>) {
        self.apply_presence_with_sources(
            discovered
                .into_iter()
                .map(|harness| (harness, DiscoverySource::Path))
                .collect(),
        );
    }

    pub(crate) fn apply_presence_with_sources(
        &self,
        discovered: Vec<(InstalledHarness, DiscoverySource)>,
    ) {
        let mut progress = self.write();
        progress.admitted.clear();
        if progress.phase != Phase::Discovered {
            progress.phase = Phase::Present;
            progress.found = discovered;
        }
    }

    /// Admits one present harness as soon as its probe answered, while the
    /// others are still being probed.
    pub(crate) fn apply_probed_with_source(
        &self,
        registry: &BindingRegistry,
        probed: &InstalledHarness,
        source: DiscoverySource,
    ) {
        admit(registry, probed.id, Some(probed));
        let mut progress = self.write();
        progress.admitted.push(probed.id);
        if progress.phase == Phase::Pending {
            return;
        }
        let answered = (probed.clone(), source);
        let mut found = progress.found.iter_mut();
        match found.find(|(known, _)| known.id == probed.id) {
            Some(known) => *known = answered,
            None => progress.found.push(answered),
        }
    }

    pub(crate) fn apply_with_sources(
        &self,
        registry: &BindingRegistry,
        discovered: Vec<(InstalledHarness, DiscoverySource)>,
    ) {
        let admitted = self.read().admitted.clone();
        let next = DiscoveryProgress {
            phase: Phase::Discovered,
            found: discovered,
            admitted: Vec::new(),
        };
        for id in DISCOVERED_HARNESSES {
            if !admitted.contains(&id) {
                admit(registry, id, next.find(id).map(|(harness, _)| harness));
            }
        }
        // One write, so no reader sees an admitted harness as checking again.
        *self.write() = next;
    }

    pub(crate) fn find(&self, harness_id: &str) -> Option<InstalledHarness> {
        self.find_with_source(harness_id)
            .map(|(harness, _)| harness)
    }

    pub(crate) fn find_with_source(
        &self,
        harness_id: &str,
    ) -> Option<(InstalledHarness, DiscoverySource)> {
        self.read().find(harness_id).cloned()
    }

    pub(crate) fn is_pending(&self) -> bool {
        self.read().phase == Phase::Pending
    }

    pub(crate) fn is_version_checking(&self, harness_id: &str) -> bool {
        let progress = self.read();
        progress.phase == Phase::Present
            && !progress.admitted.contains(&harness_id)
            && progress.find(harness_id).is_some()
    }
}
