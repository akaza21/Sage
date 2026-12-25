use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

use sage_acp_protocol::release_version::ReleaseVersion;
use serde::{Deserialize, Serialize};

use super::binary_cache::{
    BINARY_PROBE_FAILURE_BACKOFF_MS, BinaryFileIdentity, now_epoch_ms, read_binary_identity,
    write_json_atomic,
};
use super::{
    DiscoverySource, InstalledHarness, KNOWN_HARNESS_SPECS, ProbeLimits, candidates,
    known_harness_spec, minimum_harness_version, parse_harness_display_version,
    probe_target_for_source, run_version_command,
};

const MAX_PERSISTED_DISPLAY_VERSIONS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
enum CachedDisplayOutcome {
    Version(String),
    FailedAt(u64),
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedDisplayEntry {
    #[serde(flatten)]
    id: BinaryFileIdentity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed_at_ms: Option<u64>,
}

#[derive(Debug, Default)]
pub struct DisplayVersionCache {
    entries: Mutex<HashMap<BinaryFileIdentity, CachedDisplayOutcome>>,
    persist_path: Option<PathBuf>,
}

impl DisplayVersionCache {
    pub fn open_persisted(path: PathBuf) -> Self {
        let mut map = HashMap::new();
        if let Ok(raw) = fs::read_to_string(&path)
            && let Ok(list) = serde_json::from_str::<Vec<PersistedDisplayEntry>>(&raw)
        {
            for item in list.into_iter().take(MAX_PERSISTED_DISPLAY_VERSIONS) {
                let outcome = if let Some(v) = item.version.filter(|s| !s.is_empty()) {
                    CachedDisplayOutcome::Version(v)
                } else if let Some(at) = item.failed_at_ms {
                    CachedDisplayOutcome::FailedAt(at)
                } else {
                    continue;
                };
                map.insert(item.id, outcome);
            }
        }
        Self {
            entries: Mutex::new(map),
            persist_path: Some(path),
        }
    }

    pub fn clear(&self) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !guard.is_empty() {
            guard.clear();
            self.persist_snapshot(&guard);
        }
    }

    fn persist_snapshot(&self, snapshot: &HashMap<BinaryFileIdentity, CachedDisplayOutcome>) {
        let Some(path) = &self.persist_path else {
            return;
        };
        let list: Vec<PersistedDisplayEntry> = snapshot
            .iter()
            .take(MAX_PERSISTED_DISPLAY_VERSIONS)
            .map(|(id, outcome)| {
                let (version, failed_at_ms) = match outcome {
                    CachedDisplayOutcome::Version(v) => (Some(v.clone()), None),
                    CachedDisplayOutcome::FailedAt(at) => (None, Some(*at)),
                };
                PersistedDisplayEntry {
                    id: id.clone(),
                    version,
                    failed_at_ms,
                }
            })
            .collect();
        if let Ok(json) = serde_json::to_string(&list) {
            write_json_atomic(path, &json);
        }
    }

    fn lookup(&self, identity: &BinaryFileIdentity) -> Option<Option<String>> {
        let now = now_epoch_ms();
        let guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match guard.get(identity)? {
            CachedDisplayOutcome::Version(v) => Some(Some(v.clone())),
            CachedDisplayOutcome::FailedAt(at)
                if now.saturating_sub(*at) < BINARY_PROBE_FAILURE_BACKOFF_MS =>
            {
                Some(None)
            }
            CachedDisplayOutcome::FailedAt(_) => None,
        }
    }

    fn insert_outcome(&self, identity: BinaryFileIdentity, outcome: CachedDisplayOutcome) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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

#[cfg(any(test, feature = "test-support"))]
pub fn enrich_installed_harness_versions(
    present: &[InstalledHarness],
    cache: &DisplayVersionCache,
) -> Vec<InstalledHarness> {
    enrich_installed_harness_versions_each(present, cache, |_| {})
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn enrich_installed_harness_versions_each(
    present: &[InstalledHarness],
    cache: &DisplayVersionCache,
    on_each: impl Fn(&InstalledHarness) + Sync,
) -> Vec<InstalledHarness> {
    let probed = each_probed(
        present,
        |harness| display_version(harness, cache, false),
        on_each,
    );
    let mut identities = HashSet::new();
    for harness in &probed {
        collect_harness_identities(harness, false, &mut identities);
    }
    cache.retain(&identities);
    probed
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

    if present.is_empty() {
        return Vec::new();
    }
    let (probe, on_each) = (&probe, &on_each);
    let next = AtomicUsize::new(0);
    let results: Vec<Mutex<Option<(InstalledHarness, DiscoverySource)>>> =
        (0..present.len()).map(|_| Mutex::new(None)).collect();
    let workers = present.len().min(MAX_CONCURRENT_VERSION_PROBES);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let next = &next;
            let results = &results;
            scope.spawn(move || {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= present.len() {
                        break;
                    }
                    let probed = probe(&present[index]);
                    on_each(&probed);
                    *results[index]
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(probed);
                }
            });
        }
    });
    results
        .into_iter()
        .filter_map(|slot| {
            slot.into_inner()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        })
        .collect()
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn each_probed(
    present: &[InstalledHarness],
    probe: impl Fn(&InstalledHarness) -> Option<String> + Sync,
    on_each: impl Fn(&InstalledHarness) + Sync,
) -> Vec<InstalledHarness> {
    use std::sync::atomic::{AtomicUsize, Ordering};

    if present.is_empty() {
        return Vec::new();
    }
    let (probe, on_each) = (&probe, &on_each);
    let next = AtomicUsize::new(0);
    let results: Vec<Mutex<Option<InstalledHarness>>> =
        (0..present.len()).map(|_| Mutex::new(None)).collect();
    let workers = present.len().min(MAX_CONCURRENT_VERSION_PROBES);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let next = &next;
            let results = &results;
            scope.spawn(move || {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= present.len() {
                        break;
                    }
                    let harness = &present[index];
                    let probed = InstalledHarness {
                        version: probe(harness),
                        ..harness.clone()
                    };
                    on_each(&probed);
                    *results[index]
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(probed);
                }
            });
        }
    });
    results
        .into_iter()
        .filter_map(|slot| {
            slot.into_inner()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        })
        .collect()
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
    let version = spec.zip(target.as_deref()).and_then(|(spec, target)| {
        let output = run_version_command(target, spec.launch_env, ProbeLimits::PRODUCTION)?;
        parse_harness_display_version(spec.executable, &output.stdout)
            .or_else(|| parse_harness_display_version(spec.executable, &output.stderr))
            .map(|version| version.to_string())
    });
    if let Some(identity) = identity {
        let outcome = match &version {
            Some(v) => CachedDisplayOutcome::Version(v.clone()),
            None => CachedDisplayOutcome::FailedAt(now_epoch_ms()),
        };
        cache.insert_outcome(identity, outcome);
    }
    version
}
