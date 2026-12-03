use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    path::PathBuf,
};

#[cfg(test)]
use super::HarnessExecutable;
use super::{
    DiscoverySource, InstallLayout, KNOWN_INSTALL_ROOT_CAP, KnownHarnessSpec,
    validation::{expected_basenames, is_local_probe_root, validate_override_file},
};

#[derive(Clone)]
pub(super) struct Candidate {
    pub(super) executable: PathBuf,
    pub(super) source: DiscoverySource,
}

fn candidate(executable: PathBuf, source: DiscoverySource) -> Candidate {
    Candidate { executable, source }
}

pub(super) fn production_present_candidates_with_overrides(
    specs: &[KnownHarnessSpec],
    overrides: &HashMap<String, PathBuf>,
) -> Vec<(&'static str, Candidate)> {
    let mut names = Vec::new();
    for spec in specs {
        for basename in expected_basenames(spec.executable) {
            if !names.contains(basename) {
                names.push(*basename);
            }
        }
    }
    let path = scan_candidates_from_roots(
        &names,
        path_roots()
            .into_iter()
            .map(|root| (DiscoverySource::Path, root)),
    );
    let antigravity = scan_candidates_from_roots(
        &names,
        known_install_roots(InstallLayout::Antigravity)
            .into_iter()
            .map(|root| (DiscoverySource::KnownInstallRoot, root)),
    );
    let npm_global = scan_candidates_from_roots(
        &names,
        known_install_roots(InstallLayout::NpmGlobal)
            .into_iter()
            .map(|root| (DiscoverySource::KnownInstallRoot, root)),
    );
    let cursor_agent = scan_candidates_from_roots(
        &names,
        known_install_roots(InstallLayout::CursorAgent)
            .into_iter()
            .map(|root| (DiscoverySource::KnownInstallRoot, root)),
    );
    #[cfg(unix)]
    let native_claude = std::env::var_os("HOME")
        .as_deref()
        .and_then(|home| super::native_claude::launcher(std::path::Path::new(home)))
        .map(|path| candidate(path, DiscoverySource::KnownInstallRoot));
    specs
        .iter()
        .filter_map(|spec| {
            let fallback = match spec.install_layout {
                InstallLayout::Antigravity => &antigravity,
                InstallLayout::NpmGlobal => &npm_global,
                InstallLayout::CursorAgent => &cursor_agent,
            };
            #[cfg(unix)]
            let native = native_claude.as_ref();
            #[cfg(not(unix))]
            let native: Option<&Candidate> = None;
            select_spec_candidate(spec, overrides.get(spec.id), &path, fallback, native)
                .map(|candidate| (spec.id, candidate))
        })
        .collect()
}

pub(super) fn select_spec_candidate(
    spec: &KnownHarnessSpec,
    override_path: Option<&PathBuf>,
    path_candidates: &[Candidate],
    fallback_candidates: &[Candidate],
    native_claude: Option<&Candidate>,
) -> Option<Candidate> {
    if let Some(override_path) = override_path {
        let executable = validate_override_file(override_path).ok()?;
        return Some(candidate(executable, DiscoverySource::Override));
    }
    let found = path_candidates
        .iter()
        .chain(fallback_candidates)
        .find(|candidate| {
            expected_basenames(spec.executable).iter().any(|name| {
                candidate.executable.file_name() == Some(OsStr::new(name))
                    && super::validation::authentic_harness_file(&candidate.executable, name)
            })
        })
        .cloned();
    #[cfg(unix)]
    let found = found.or_else(|| match spec.executable {
        super::HarnessExecutable::Claude => native_claude.cloned(),
        _ => None,
    });
    #[cfg(not(unix))]
    let _ = native_claude;
    found
}

pub(super) fn path_candidates_for_basename(expected_basename: &str) -> Vec<PathBuf> {
    path_roots()
        .into_iter()
        .map(|root| root.join(expected_basename))
        .collect()
}

fn path_roots() -> Vec<PathBuf> {
    path_roots_from(std::env::var_os("PATH").as_deref())
}

pub(super) fn path_roots_from(path: Option<&OsStr>) -> Vec<PathBuf> {
    let roots: Vec<PathBuf> = path
        .map(|path| std::env::split_paths(path).collect())
        .unwrap_or_default();
    bounded_path_roots(roots)
}

pub(super) fn bounded_path_roots(roots: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    roots
        .into_iter()
        .filter_map(normalized_probe_root)
        .filter(|root| seen.insert(root.clone()))
        .collect()
}

fn normalized_probe_root(root: PathBuf) -> Option<PathBuf> {
    if !is_local_probe_root(&root) {
        return None;
    }
    // Follow directory symlinks and NTFS junctions (nvm-windows, fnm, scoop,
    // Homebrew), then verify the resolved target stays a local non-symlink dir.
    if !std::fs::metadata(&root).ok()?.is_dir() {
        return None;
    }
    let canonical = root.canonicalize().ok()?;
    let canonical_meta = canonical.symlink_metadata().ok()?;
    if !canonical_meta.is_dir() || canonical_meta.file_type().is_symlink() {
        return None;
    }
    is_local_probe_root(&canonical).then_some(canonical)
}

pub(super) fn known_install_roots(install_layout: InstallLayout) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        known_install_roots_from_windows_env(
            install_layout,
            std::env::var_os("USERPROFILE").as_deref(),
            std::env::var_os("APPDATA").as_deref(),
            std::env::var_os("LOCALAPPDATA").as_deref(),
        )
    }
    #[cfg(not(windows))]
    {
        known_install_roots_from_home(install_layout, std::env::var_os("HOME").as_deref())
    }
}

#[cfg(windows)]
pub(crate) fn known_install_roots_from_windows_env(
    install_layout: InstallLayout,
    user_profile: Option<&OsStr>,
    app_data: Option<&OsStr>,
    local_app_data: Option<&OsStr>,
) -> Vec<PathBuf> {
    let raw: Vec<PathBuf> = match install_layout {
        InstallLayout::Antigravity => {
            let mut roots = Vec::new();
            if let Some(local_app_data) = local_app_data {
                roots.push(PathBuf::from(local_app_data).join("agy").join("bin"));
            }
            if let Some(profile) = user_profile {
                roots.push(PathBuf::from(profile).join(".local").join("bin"));
            }
            roots
        }
        InstallLayout::CursorAgent => local_app_data
            .map(|root| PathBuf::from(root).join("cursor-agent"))
            .into_iter()
            .collect(),
        InstallLayout::NpmGlobal => {
            let mut roots = Vec::new();
            if let Some(profile) = user_profile {
                let profile = PathBuf::from(profile);
                roots.push(profile.join(".local").join("bin"));
            }
            if let Some(app_data) = app_data {
                roots.push(PathBuf::from(app_data).join("npm"));
            }
            if let Some(local_app_data) = local_app_data {
                roots.push(PathBuf::from(local_app_data).join("pnpm"));
            }
            if let Some(app_data) = app_data {
                roots.push(PathBuf::from(app_data).join("pnpm"));
            }
            if let Some(profile) = user_profile {
                let profile = PathBuf::from(profile);
                roots.push(profile.join(".bun").join("bin"));
                roots.push(profile.join(".volta").join("bin"));
                roots.push(profile.join("scoop").join("shims"));
                roots.push(profile.join(".cargo").join("bin"));
                roots.push(profile.join(".opencode").join("bin"));
            }
            roots
        }
    };
    dedup_local_roots(raw)
}

#[cfg(all(test, windows))]
pub(crate) fn known_install_roots_from_windows(
    install_layout: InstallLayout,
    app_data: Option<&OsStr>,
    local_app_data: Option<&OsStr>,
) -> Vec<PathBuf> {
    known_install_roots_from_windows_env(install_layout, None, app_data, local_app_data)
}

#[cfg(all(test, windows))]
pub(crate) fn known_install_roots_from_app_data(app_data: Option<&OsStr>) -> Vec<PathBuf> {
    known_install_roots_from_windows(InstallLayout::NpmGlobal, app_data, None)
}

#[cfg(not(windows))]
pub(crate) fn known_install_roots_from_home(
    install_layout: InstallLayout,
    home: Option<&OsStr>,
) -> Vec<PathBuf> {
    if install_layout == InstallLayout::CursorAgent {
        return Vec::new();
    }
    if install_layout == InstallLayout::Antigravity {
        let mut raw = Vec::new();
        if let Some(home) = home {
            raw.push(PathBuf::from(home).join(".local").join("bin"));
        }
        raw.push(PathBuf::from("/opt/homebrew/bin"));
        raw.push(PathBuf::from("/usr/local/bin"));
        return dedup_local_roots(raw);
    }
    let mut raw = Vec::new();
    if let Some(home) = home {
        let home = PathBuf::from(home);
        raw.push(home.join(".local").join("bin"));
    }
    raw.push(PathBuf::from("/opt/homebrew/bin"));
    raw.push(PathBuf::from("/usr/local/bin"));
    if let Some(home) = home {
        let home = PathBuf::from(home);
        raw.push(home.join(".npm-global").join("bin"));
        raw.push(home.join(".bun").join("bin"));
        raw.push(home.join(".volta").join("bin"));
        raw.push(home.join(".cargo").join("bin"));
        raw.push(home.join(".opencode").join("bin"));
    }
    dedup_local_roots(raw)
}

fn dedup_local_roots(raw: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    raw.into_iter()
        .filter(|root| is_local_probe_root(root) && seen.insert(root.clone()))
        .take(KNOWN_INSTALL_ROOT_CAP)
        .collect()
}

#[cfg(test)]
pub(super) fn candidates_from_roots(
    basenames: &[&str],
    roots: impl IntoIterator<Item = (DiscoverySource, PathBuf)>,
) -> Vec<Candidate> {
    let mut seen = HashSet::new();
    roots
        .into_iter()
        .filter(|(_, root)| seen.insert(root.clone()))
        .flat_map(|(source, root)| {
            basenames
                .iter()
                .map(move |basename| candidate(root.join(basename), source))
        })
        .collect()
}

pub(super) fn scan_candidates_from_roots(
    wanted_names: &[&str],
    roots: impl IntoIterator<Item = (DiscoverySource, PathBuf)>,
) -> Vec<Candidate> {
    let mut seen = HashSet::new();
    roots
        .into_iter()
        .filter_map(|(source, root)| {
            let root = normalized_probe_root(root)?;
            seen.insert(root.clone()).then_some((source, root))
        })
        .flat_map(|(source, root)| {
            wanted_names.iter().filter_map(move |name| {
                let executable = root.join(name);
                matches!(
                    executable.symlink_metadata(),
                    Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink()
                )
                .then(|| candidate(executable, source))
            })
        })
        .collect()
}

#[cfg(test)]
pub(super) fn candidates_for_test(
    harness: HarnessExecutable,
    roots: impl IntoIterator<Item = (DiscoverySource, PathBuf)>,
) -> Vec<Candidate> {
    candidates_from_roots(expected_basenames(harness), roots)
}
