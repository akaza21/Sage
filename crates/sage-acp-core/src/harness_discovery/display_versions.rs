use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::UNIX_EPOCH,
};

use serde::{Deserialize, Serialize};

use super::{
    DiscoverySource, InstalledHarness, KNOWN_HARNESS_SPECS, ProbeLimits, candidates,
    known_harness_spec, parse_harness_display_version, probe_target_for_source,
    run_version_command,
};

const MAX_PERSISTED_DISPLAY_VERSIONS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DisplayFileIdentity {
    canonical_path: PathBuf,
    byte_len: u64,
    modified_ms: u128,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedDisplayEntry {
    canonical_path: String,
    byte_len: u64,
    modified_ms: u128,
    version: String,
}

#[derive(Debug, Default)]
pub struct DisplayVersionCache {
    entries: Mutex<HashMap<DisplayFileIdentity, String>>,
    persist_path: Option<PathBuf>,
}

impl DisplayVersionCache {
    pub fn open_persisted(path: PathBuf) -> Self {
        let mut map = HashMap::new();
        if let Ok(raw) = fs::read_to_string(&path)
            && let Ok(list) = serde_json::from_str::<Vec<PersistedDisplayEntry>>(&raw)
        {
            for item in list.into_iter().take(MAX_PERSISTED_DISPLAY_VERSIONS) {
                map.insert(
                    DisplayFileIdentity {
                        canonical_path: PathBuf::from(item.canonical_path),
                        byte_len: item.byte_len,
                        modified_ms: item.modified_ms,
                    },
                    item.version,
                );
            }
        }
        Self {
            entries: Mutex::new(map),
            persist_path: Some(path),
        }
    }

    fn persist_snapshot(&self, snapshot: &HashMap<DisplayFileIdentity, String>) {
        let Some(path) = &self.persist_path else {
            return;
        };
        let list: Vec<PersistedDisplayEntry> = snapshot
            .iter()
            .take(MAX_PERSISTED_DISPLAY_VERSIONS)
            .map(|(id, version)| PersistedDisplayEntry {
                canonical_path: id.canonical_path.to_string_lossy().into_owned(),
                byte_len: id.byte_len,
                modified_ms: id.modified_ms,
                version: version.clone(),
            })
            .collect();
        if let Ok(json) = serde_json::to_string(&list) {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
            if fs::write(&tmp, json).is_ok() {
                if fs::rename(&tmp, path).is_err() {
                    let _ = fs::remove_file(path);
                    let _ = fs::rename(&tmp, path);
                }
                let _ = fs::remove_file(&tmp);
            }
        }
    }

    fn version(&self, identity: &DisplayFileIdentity) -> Option<String> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(identity)
            .cloned()
    }

    fn insert(&self, identity: DisplayFileIdentity, version: String) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let changed = guard.get(&identity).map(String::as_str) != Some(version.as_str());
        if guard.len() >= MAX_PERSISTED_DISPLAY_VERSIONS
            && !guard.contains_key(&identity)
            && let Some(oldest) = guard.keys().next().cloned()
        {
            guard.remove(&oldest);
        }
        guard.insert(identity, version);
        if changed {
            self.persist_snapshot(&guard);
        }
    }

    fn retain(&self, identities: &HashSet<DisplayFileIdentity>) {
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

fn display_file_identity(path: &Path) -> Option<DisplayFileIdentity> {
    let metadata = fs::metadata(path).ok()?;
    let modified_ms = metadata
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    Some(DisplayFileIdentity {
        canonical_path: path.canonicalize().ok()?,
        byte_len: metadata.len(),
        modified_ms,
    })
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
    identities: &mut HashSet<DisplayFileIdentity>,
) {
    if let Some(target) = known_harness_spec(harness.id)
        .and_then(|spec| probe_target_for_source(spec.executable, &harness.executable, is_override))
        && let Some(id) = display_file_identity(&target)
    {
        identities.insert(id);
    }
    if let Some(id) = display_file_identity(&harness.executable) {
        identities.insert(id);
    }
}

fn resolve_harness_version_with_fallback(
    harness: &InstalledHarness,
    source: DiscoverySource,
    cache: &DisplayVersionCache,
) -> (InstalledHarness, DiscoverySource) {
    let is_override = source == DiscoverySource::Override;
    if let Some(version) = display_version(harness, cache, is_override) {
        return (
            InstalledHarness {
                version: Some(version),
                ..harness.clone()
            },
            source,
        );
    }
    if !is_override && let Some(spec) = known_harness_spec(harness.id) {
        let initial_canonical = harness.executable.canonicalize().ok();
        let env_candidates = candidates::production_candidates_for_spec(spec);
        let came_from_env = env_candidates.iter().any(|c| {
            c.executable == harness.executable
                || initial_canonical
                    .as_ref()
                    .is_some_and(|init| c.executable.canonicalize().ok().as_ref() == Some(init))
        });
        if came_from_env {
            for candidate in env_candidates {
                if candidate.executable == harness.executable {
                    continue;
                }
                if let (Some(init), Ok(cand_canon)) =
                    (&initial_canonical, candidate.executable.canonicalize())
                    && *init == cand_canon
                {
                    continue;
                }
                let alt = InstalledHarness {
                    id: harness.id,
                    executable: candidate.executable,
                    version: None,
                };
                if let Some(version) = display_version(&alt, cache, false) {
                    return (
                        InstalledHarness {
                            version: Some(version),
                            ..alt
                        },
                        candidate.source,
                    );
                }
            }
        }
    }
    (
        InstalledHarness {
            version: None,
            ..harness.clone()
        },
        source,
    )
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
    let identity = target.as_deref().and_then(display_file_identity);
    if let Some(version) = identity
        .as_ref()
        .and_then(|identity| cache.version(identity))
    {
        return Some(version);
    }
    let version = spec.zip(target.as_deref()).and_then(|(spec, target)| {
        let output = run_version_command(target, spec.launch_env, ProbeLimits::PRODUCTION)?;
        parse_harness_display_version(spec.executable, &output.stdout)
            .or_else(|| parse_harness_display_version(spec.executable, &output.stderr))
            .map(|version| version.to_string())
    });
    if let (Some(identity), Some(version)) = (identity, &version) {
        cache.insert(identity, version.clone());
    }
    version
}
