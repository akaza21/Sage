use std::{
    collections::HashMap,
    sync::{Arc, RwLock},
};

use sage_acp_core::{BinaryFileIdentity, DiscoverySource, InstalledHarness, read_binary_identity};
use sage_acp_service::BindingRegistry;

#[derive(Debug)]
enum DiscoverySnapshot {
    Pending,
    Presence(Vec<InstalledHarness>),
    Discovered(Vec<InstalledHarness>),
}

#[derive(Debug)]
struct DiscoveryProgress {
    snapshot: DiscoverySnapshot,
    sources: HashMap<&'static str, DiscoverySource>,
    /// The present harnesses this discovery has already admitted; each is
    /// admitted once, as soon as its own probe answers.
    admitted: Vec<&'static str>,
    /// Each discovered binary's `path + size + mtime` when discovery last admitted it.
    identities: HashMap<&'static str, BinaryFileIdentity>,
}

#[derive(Debug, Clone)]
pub(crate) struct DiscoveryState(Arc<RwLock<DiscoveryProgress>>);

impl Default for DiscoveryState {
    fn default() -> Self {
        Self(Arc::new(RwLock::new(DiscoveryProgress {
            snapshot: DiscoverySnapshot::Pending,
            sources: HashMap::new(),
            admitted: Vec::new(),
            identities: HashMap::new(),
        })))
    }
}

/// The curated harnesses discovery admits; one absent from a discovery is
/// admitted as absent when it settles.
const DISCOVERED_HARNESSES: [&str; 5] = ["codex", "claude-code", "opencode", "antigravity", "pi"];

fn admit(registry: &BindingRegistry, id: &str, discovered: Option<&InstalledHarness>) {
    match id {
        "codex" => registry.admit_discovered_codex(discovered),
        "claude-code" => registry.claude_sdk_admission().apply_discovery(
            discovered
                .and_then(|candidate| {
                    Some(InstalledHarness {
                        executable: crate::claude_auth::native_claude_executable(
                            &candidate.executable,
                        )?,
                        ..candidate.clone()
                    })
                })
                .as_ref(),
        ),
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
        if !matches!(progress.snapshot, DiscoverySnapshot::Discovered(_)) {
            progress.sources = discovered
                .iter()
                .map(|(harness, source)| (harness.id, *source))
                .collect();
            progress.snapshot = DiscoverySnapshot::Presence(
                discovered.into_iter().map(|(harness, _)| harness).collect(),
            );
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
        progress.sources.insert(probed.id, source);
        if let DiscoverySnapshot::Presence(harnesses) | DiscoverySnapshot::Discovered(harnesses) =
            &mut progress.snapshot
        {
            match harnesses.iter_mut().find(|known| known.id == probed.id) {
                Some(known) => *known = probed.clone(),
                None => harnesses.push(probed.clone()),
            }
        }
    }

    pub(crate) fn apply_with_sources(
        &self,
        registry: &BindingRegistry,
        discovered: Vec<(InstalledHarness, DiscoverySource)>,
    ) {
        let items: Vec<InstalledHarness> = discovered
            .iter()
            .map(|(harness, _)| harness.clone())
            .collect();
        let sources: HashMap<&'static str, DiscoverySource> = discovered
            .into_iter()
            .map(|(harness, source)| (harness.id, source))
            .collect();
        let identities = binary_identities(&items);
        let admitted = self.read().admitted.clone();
        for id in DISCOVERED_HARNESSES {
            if !admitted.contains(&id) {
                admit(
                    registry,
                    id,
                    items.iter().find(|candidate| candidate.id == id),
                );
            }
        }
        // One write, so no reader sees an admitted harness as checking again.
        let mut progress = self.write();
        progress.admitted.clear();
        progress.identities = identities.into_iter().collect();
        progress.sources = sources;
        progress.snapshot = DiscoverySnapshot::Discovered(items);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn replace(&self, discovered: Vec<InstalledHarness>) {
        let mut progress = self.write();
        progress.sources.clear();
        progress.snapshot = DiscoverySnapshot::Discovered(discovered);
    }

    pub(crate) fn find(&self, harness_id: &str) -> Option<InstalledHarness> {
        self.find_with_source(harness_id)
            .map(|(harness, _)| harness)
    }

    pub(crate) fn find_with_source(
        &self,
        harness_id: &str,
    ) -> Option<(InstalledHarness, Option<DiscoverySource>)> {
        let progress = self.read();
        let source = progress.sources.get(harness_id).copied();
        match &progress.snapshot {
            DiscoverySnapshot::Pending => None,
            DiscoverySnapshot::Presence(discovered) | DiscoverySnapshot::Discovered(discovered) => {
                discovered
                    .iter()
                    .find(|candidate| candidate.id == harness_id)
                    .cloned()
                    .map(|harness| (harness, source))
            }
        }
    }

    fn changed_binaries(&self) -> Vec<&'static str> {
        let current = match &self.read().snapshot {
            DiscoverySnapshot::Discovered(items) => binary_identities(items),
            DiscoverySnapshot::Pending | DiscoverySnapshot::Presence(_) => return Vec::new(),
        };
        let mut progress = self.write();
        let mut changed = Vec::new();
        for (id, identity) in current {
            if progress.identities.get(id) != Some(&identity) {
                progress.identities.insert(id, identity);
                changed.push(id);
            }
        }
        changed
    }

    pub(crate) fn is_pending(&self) -> bool {
        matches!(self.read().snapshot, DiscoverySnapshot::Pending)
    }

    pub(crate) fn is_version_checking(&self, harness_id: &str) -> bool {
        let progress = self.read();
        match &progress.snapshot {
            DiscoverySnapshot::Presence(discovered) => {
                !progress.admitted.contains(&harness_id)
                    && discovered
                        .iter()
                        .any(|candidate| candidate.id == harness_id)
            }
            DiscoverySnapshot::Pending | DiscoverySnapshot::Discovered(_) => false,
        }
    }
}

fn binary_identities(items: &[InstalledHarness]) -> Vec<(&'static str, BinaryFileIdentity)> {
    items
        .iter()
        .filter_map(|harness| Some((harness.id, read_binary_identity(&harness.executable)?)))
        .collect()
}

impl crate::HarnessCatalog {
    /// Harnesses whose discovered binary changed (`path + size + mtime`) since discovery admitted
    /// it, re-armed so each change reports once. Metadata reads only and never a subprocess, so
    /// window focus can afford it (`H4`).
    pub fn changed_harness_binaries(&self) -> Vec<&'static str> {
        self.discovered.changed_binaries()
    }
}
