use sage_core::sync::lock;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use sage_acp_protocol::release_version::ReleaseVersion;
use serde::{Deserialize, Serialize};

use super::binary_cache::{
    BINARY_PROBE_FAILURE_BACKOFF_MS, BinaryFileIdentity, now_epoch_ms, read_binary_identity,
    write_json_atomic,
};
use super::{
    DiscoverySource, InstalledHarness, KNOWN_HARNESS_SPECS, candidates, known_harness_spec,
    minimum_harness_version, probe_target_for_source, probe_version,
};

const MAX_PERSISTED_DISPLAY_VERSIONS: usize = 32;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ProbeOutcome {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed_at_ms: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedDisplayEntry {
    #[serde(flatten)]
    id: BinaryFileIdentity,
    #[serde(flatten)]
    outcome: ProbeOutcome,
}

#[derive(Debug, Default)]
pub struct DisplayVersionCache {
    entries: Mutex<HashMap<BinaryFileIdentity, ProbeOutcome>>,
    persist_path: Option<PathBuf>,
}

impl DisplayVersionCache {
    pub fn open_persisted(path: PathBuf) -> Self {
        let mut map = HashMap::new();
        if let Ok(raw) = fs::read_to_string(&path)
            && let Ok(list) = serde_json::from_str::<Vec<PersistedDisplayEntry>>(&raw)
        {
            for item in list.into_iter().take(MAX_PERSISTED_DISPLAY_VERSIONS) {
                let version = item.outcome.version.filter(|version| !version.is_empty());
                let failed_at_ms = item.outcome.failed_at_ms.filter(|_| version.is_none());
                let outcome = ProbeOutcome {
                    version,
                    failed_at_ms,
                };
                if outcome != ProbeOutcome::default() {
                    map.insert(item.id, outcome);
                }
            }
        }
        Self {
            entries: Mutex::new(map),
            persist_path: Some(path),
        }
    }

    pub fn clear(&self) {
        let mut guard = lock(&self.entries);
        if !guard.is_empty() {
            guard.clear();
            self.persist_snapshot(&guard);
        }
    }

    fn persist_snapshot(&self, snapshot: &HashMap<BinaryFileIdentity, ProbeOutcome>) {
        let Some(path) = &self.persist_path else {
            return;
        };
        let list: Vec<PersistedDisplayEntry> = snapshot
            .iter()
            .take(MAX_PERSISTED_DISPLAY_VERSIONS)
            .map(|(id, outcome)| PersistedDisplayEntry {
                id: id.clone(),
                outcome: outcome.clone(),
            })
            .collect();
        if let Ok(json) = serde_json::to_string(&list) {
            write_json_atomic(path, &json);
        }
    }

    fn lookup(&self, identity: &BinaryFileIdentity) -> Option<Option<String>> {
        let guard = lock(&self.entries);
        let outcome = guard.get(identity)?;
        let expired = outcome
            .failed_at_ms
            .is_some_and(|at| now_epoch_ms().saturating_sub(at) >= BINARY_PROBE_FAILURE_BACKOFF_MS);
        (!expired).then(|| outcome.version.clone())
    }

    fn insert_outcome(&self, identity: BinaryFileIdentity, outcome: ProbeOutcome) {
        let mut guard = lock(&self.entries);
        let changed = guard.get(&identity) != Some(&outcome);
        if guard.len() >= MAX_PERSISTED_DISPLAY_VERSIONS
            && !guard.contains_key(&identity)
            && let Some(oldest) = guard.keys().next().cloned()
        {
            guard.remove(&oldest);
        }
        guard.insert(identity, outcome);
        if changed {
            self.persist_snapshot(&guard);
        }
    }

    fn retain(&self, identities: &HashSet<BinaryFileIdentity>) {
        let mut guard = lock(&self.entries);
        let before = guard.len();
        guard.retain(|identity, _| identities.contains(identity));
        if guard.len() != before {
            self.persist_snapshot(&guard);
        }
    }
}

pub fn discover_installed_harness_presence_with_overrides(
    overrides: &HashMap<String, PathBuf>,
) -> Vec<(InstalledHarness, DiscoverySource)> {
    candidates::production_present_candidates_with_overrides(KNOWN_HARNESS_SPECS, overrides)
        .into_iter()
        .map(|(id, candidate)| {
            (
                InstalledHarness {
                    id,
                    executable: candidate.executable,
                    version: None,
                },
                candidate.source,
            )
        })
        .collect()
}

/// Every agent program and Node on this computer. It differs once one was added, updated or
/// removed, and only reads file metadata.
pub fn installed_programs(overrides: &HashMap<String, PathBuf>) -> HashSet<BinaryFileIdentity> {
    candidates::installed_candidates(KNOWN_HARNESS_SPECS)
        .into_iter()
        .map(|candidate| candidate.executable)
        .chain(overrides.values().cloned())
        .chain(crate::node_candidates())
        .filter_map(|program| read_binary_identity(&program))
        .collect()
}

pub fn enrich_installed_harness_versions_each_with_sources(
    present: &[(InstalledHarness, DiscoverySource)],
    cache: &DisplayVersionCache,
    on_each: impl Fn(&(InstalledHarness, DiscoverySource)) + Sync,
) -> Vec<(InstalledHarness, DiscoverySource)> {
    let probed = each_probed_with_sources(
        present,
        |(harness, source)| resolve_harness_version_with_fallback(harness, *source, cache),
        on_each,
    );
    let mut identities = HashSet::new();
    for (harness, source) in &probed {
        let is_override = *source == DiscoverySource::Override;
        collect_harness_identities(harness, is_override, &mut identities);
    }
    cache.retain(&identities);
    probed
}

fn collect_harness_identities(
    harness: &InstalledHarness,
    is_override: bool,
    identities: &mut HashSet<BinaryFileIdentity>,
) {
    if let Some(target) = known_harness_spec(harness.id)
        .and_then(|spec| probe_target_for_source(spec.executable, &harness.executable, is_override))
        && let Some(id) = read_binary_identity(&target)
    {
        identities.insert(id);
    }
    if let Some(id) = read_binary_identity(&harness.executable) {
        identities.insert(id);
    }
}

fn resolve_harness_version_with_fallback(
    harness: &InstalledHarness,
    source: DiscoverySource,
    cache: &DisplayVersionCache,
) -> (InstalledHarness, DiscoverySource) {
    let is_override = source == DiscoverySource::Override;
    let first = InstalledHarness {
        version: display_version(harness, cache, is_override),
        ..harness.clone()
    };
    if is_override || is_supported(&first) {
        return (first, source);
    }
    let candidates = known_harness_spec(harness.id)
        .map(candidates::production_candidates_for_spec)
        .unwrap_or_default();
    let program = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let initial = program(&harness.executable);
    if !candidates
        .iter()
        .any(|candidate| program(&candidate.executable) == initial)
    {
        return (first, source);
    }
    let mut best = (first, source);
    for candidate in candidates {
        if program(&candidate.executable) == initial {
            continue;
        }
        let mut other = InstalledHarness {
            id: harness.id,
            executable: candidate.executable,
            version: None,
        };
        other.version = display_version(&other, cache, false);
        if is_supported(&other) {
            return (other, candidate.source);
        }
        if best.0.version.is_none() && other.version.is_some() {
            best = (other, candidate.source);
        }
    }
    best
}

fn is_supported(harness: &InstalledHarness) -> bool {
    let Some(version) = harness.version.as_deref() else {
        return false;
    };
    let Some(minimum) = minimum_harness_version(harness.id).and_then(ReleaseVersion::parse) else {
        return true;
    };
    ReleaseVersion::parse(version).is_some_and(|version| version >= minimum)
}

const MAX_CONCURRENT_VERSION_PROBES: usize = 4;

fn each_probed_with_sources(
    present: &[(InstalledHarness, DiscoverySource)],
    probe: impl Fn(&(InstalledHarness, DiscoverySource)) -> (InstalledHarness, DiscoverySource) + Sync,
    on_each: impl Fn(&(InstalledHarness, DiscoverySource)) + Sync,
) -> Vec<(InstalledHarness, DiscoverySource)> {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let next = AtomicUsize::new(0);
    let slots: Vec<OnceLock<_>> = present.iter().map(|_| OnceLock::new()).collect();
    let work = || {
        while let Some((item, slot)) = {
            let index = next.fetch_add(1, Ordering::Relaxed);
            present.get(index).zip(slots.get(index))
        } {
            let probed = probe(item);
            on_each(&probed);
            let _ = slot.set(probed);
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..present.len().min(MAX_CONCURRENT_VERSION_PROBES) {
            scope.spawn(work);
        }
    });
    slots.into_iter().filter_map(OnceLock::into_inner).collect()
}

fn display_version(
    harness: &InstalledHarness,
    cache: &DisplayVersionCache,
    is_override: bool,
) -> Option<String> {
    let spec = known_harness_spec(harness.id);
    let target = spec.and_then(|spec| {
        probe_target_for_source(spec.executable, &harness.executable, is_override)
    });
    let identity = target.as_deref().and_then(read_binary_identity);
    if let Some(cached) = identity.as_ref().and_then(|id| cache.lookup(id)) {
        return cached;
    }
    let version = spec
        .zip(target.as_deref())
        .and_then(|(spec, target)| probe_version(spec, target));
    if let Some(identity) = identity {
        let outcome = ProbeOutcome {
            version: version.clone(),
            failed_at_ms: version.is_none().then(now_epoch_ms),
        };
        cache.insert_outcome(identity, outcome);
    }
    version
}
