use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

use super::{
    DiscoverySource, InstalledHarness, KNOWN_HARNESS_SPECS, ProbeLimits, candidates,
    known_harness_spec, parse_harness_display_version, probe_target_for_source,
    run_version_command,
};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DisplayFileIdentity {
    canonical_path: PathBuf,
    byte_len: u64,
    modified: SystemTime,
}

#[derive(Debug, Default)]
pub(crate) struct DisplayVersionCache {
    entries: Mutex<HashMap<DisplayFileIdentity, String>>,
}

impl DisplayVersionCache {
    fn version(&self, identity: &DisplayFileIdentity) -> Option<String> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(identity)
            .cloned()
    }

    fn insert(&self, identity: DisplayFileIdentity, version: String) {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(identity, version);
    }

    fn retain(&self, identities: &HashSet<DisplayFileIdentity>) {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|identity, _| identities.contains(identity));
    }
}

fn display_file_identity(path: &Path) -> Option<DisplayFileIdentity> {
    let metadata = fs::metadata(path).ok()?;
    Some(DisplayFileIdentity {
        canonical_path: path.canonicalize().ok()?,
        byte_len: metadata.len(),
        modified: metadata.modified().ok()?,
    })
}

pub(crate) fn discover_installed_harness_presence_with_overrides(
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

#[cfg(test)]
pub(crate) fn enrich_installed_harness_versions(
    present: &[InstalledHarness],
    cache: &DisplayVersionCache,
) -> Vec<InstalledHarness> {
    enrich_installed_harness_versions_each(present, cache, |_| {})
}

/// Probes every present harness at once and hands each result to `on_each`
/// as soon as that harness answers, so a slow `--version` (a Node CLI's cold
/// start) never holds back the harnesses that already answered.
#[cfg(test)]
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

pub(crate) fn enrich_installed_harness_versions_each_with_sources(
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

pub(super) fn each_probed(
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
    // A failed probe is not remembered: the first run of a just-updated CLI
    // can miss the deadline, and a refresh must try it again.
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
                    // Pi answers only once Claude Code was handed on first.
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
