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
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, json).is_ok() {
                let _ = fs::rename(&tmp, path);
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
    let identities = present
        .iter()
        .filter_map(|harness| display_file_identity(&harness.executable))
        .collect::<HashSet<_>>();
    cache.retain(&identities);
    each_probed(
        present,
        |harness| display_version(harness, cache, false),
        on_each,
    )
}

pub fn enrich_installed_harness_versions_each_with_sources(
    present: &[(InstalledHarness, DiscoverySource)],
    cache: &DisplayVersionCache,
    on_each: impl Fn(&(InstalledHarness, DiscoverySource)) + Sync,
) -> Vec<(InstalledHarness, DiscoverySource)> {
    let identities = present
        .iter()
        .filter_map(|(harness, _)| display_file_identity(&harness.executable))
        .collect::<HashSet<_>>();
    cache.retain(&identities);
    let source_by_id: HashMap<&'static str, DiscoverySource> = present
        .iter()
        .map(|(harness, source)| (harness.id, *source))
        .collect();
    let items: Vec<InstalledHarness> = present.iter().map(|(h, _)| h.clone()).collect();
    each_probed(
        &items,
        |harness| {
            let is_override = source_by_id.get(harness.id) == Some(&DiscoverySource::Override);
            display_version(harness, cache, is_override)
        },
        |probed| {
            let source = source_by_id
                .get(probed.id)
                .copied()
                .unwrap_or(DiscoverySource::Path);
            on_each(&(probed.clone(), source));
        },
    )
    .into_iter()
    .map(|probed| {
        let source = source_by_id
            .get(probed.id)
            .copied()
            .unwrap_or(DiscoverySource::Path);
        (probed, source)
    })
    .collect()
}

const MAX_CONCURRENT_VERSION_PROBES: usize = 2;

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
        let output = run_version_command(target, ProbeLimits::PRODUCTION)?;
        parse_harness_display_version(spec.executable, &output.stdout)
            .or_else(|| parse_harness_display_version(spec.executable, &output.stderr))
            .map(|version| version.to_string())
    });
    if let (Some(identity), Some(version)) = (identity, &version) {
        cache.insert(identity, version.clone());
    }
    version
}

#[cfg(test)]
mod tests {
    use std::{
        path::PathBuf,
        sync::mpsc,
        time::{Duration, Instant},
    };

    use super::{InstalledHarness, each_probed};

    fn present(id: &'static str) -> InstalledHarness {
        InstalledHarness {
            id,
            executable: PathBuf::from(id),
            version: None,
        }
    }

    #[test]
    fn a_harness_that_answers_is_handed_on_while_a_slow_one_is_still_probing() {
        let (answered, seen) = mpsc::channel();
        let seen = std::sync::Mutex::new(seen);
        let started = Instant::now();
        let probed = each_probed(
            &[present("pi"), present("claude-code")],
            |harness| {
                if harness.id == "pi" {
                    let first = seen
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(10))
                        .ok();
                    return first.map(|id: &str| format!("after {id}"));
                }
                Some("2.1.0".into())
            },
            |harness| {
                if harness.id == "claude-code" {
                    answered.send(harness.id).unwrap();
                }
            },
        );
        assert!(started.elapsed() < Duration::from_secs(10));
        let version = |id| {
            probed
                .iter()
                .find(|harness| harness.id == id)
                .and_then(|harness| harness.version.clone())
        };
        assert_eq!(version("claude-code").as_deref(), Some("2.1.0"));
        assert_eq!(version("pi").as_deref(), Some("after claude-code"));
    }

    #[test]
    fn a_harness_whose_probe_fails_is_still_handed_on_without_a_version() {
        let handed = std::sync::Mutex::new(Vec::new());
        each_probed(
            &[present("codex")],
            |_| None,
            |harness| handed.lock().unwrap().push(harness.clone()),
        );
        let handed = handed.into_inner().unwrap();
        assert_eq!(handed.len(), 1);
        assert_eq!(handed[0].id, "codex");
        assert!(handed[0].version.is_none());
    }
}
