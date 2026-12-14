use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    path::{Component, Path, PathBuf},
};

use super::{
    DiscoverySource, InstallLayout, KNOWN_INSTALL_ROOT_CAP, KnownHarnessSpec,
    validation::{
        authentic_harness_file, basename_matches, expected_basenames, is_local_probe_root,
        resolve_local_dir, resolve_local_file, validate_override_file,
    },
};

#[derive(Clone)]
pub(crate) struct Candidate {
    pub executable: PathBuf,
    pub source: DiscoverySource,
}

fn candidate(executable: PathBuf, source: DiscoverySource) -> Candidate {
    Candidate { executable, source }
}

pub(crate) fn production_present_candidates_with_overrides(
    specs: &[KnownHarnessSpec],
    overrides: &HashMap<String, PathBuf>,
) -> Vec<(&'static str, Candidate)> {
    production_candidate_lists_with_overrides(specs, overrides)
        .into_iter()
        .filter_map(|(id, mut list)| {
            let first = list.drain(..).next()?;
            Some((id, first))
        })
        .collect()
}

pub(crate) fn production_candidate_lists_with_overrides(
    specs: &[KnownHarnessSpec],
    overrides: &HashMap<String, PathBuf>,
) -> Vec<(&'static str, Vec<Candidate>)> {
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
    #[cfg(windows)]
    let native_claude = std::env::var_os("LOCALAPPDATA")
        .as_deref()
        .and_then(|local| {
            super::windows_claude::discover_windows_claude_desktop_bundle(std::path::Path::new(
                local,
            ))
        })
        .map(|path| candidate(path, DiscoverySource::KnownInstallRoot));
    specs
        .iter()
        .filter_map(|spec| {
            let fallback = match spec.install_layout {
                InstallLayout::Antigravity => &antigravity,
                InstallLayout::NpmGlobal => &npm_global,
                InstallLayout::CursorAgent => &cursor_agent,
            };
            #[cfg(any(unix, windows))]
            let native = native_claude.as_ref();
            #[cfg(not(any(unix, windows)))]
            let native: Option<&Candidate> = None;
            let list =
                select_spec_candidates(spec, overrides.get(spec.id), &path, fallback, native);
            (!list.is_empty()).then_some((spec.id, list))
        })
        .collect()
}

pub(crate) fn production_candidates_for_spec(spec: &KnownHarnessSpec) -> Vec<Candidate> {
    let names = expected_basenames(spec.executable);
    let path = scan_candidates_from_roots(
        names,
        path_roots()
            .into_iter()
            .map(|root| (DiscoverySource::Path, root)),
    );
    let fallback = scan_candidates_from_roots(
        names,
        known_install_roots(spec.install_layout)
            .into_iter()
            .map(|root| (DiscoverySource::KnownInstallRoot, root)),
    );
    #[cfg(unix)]
    let native = (spec.executable == super::HarnessExecutable::Claude)
        .then(|| {
            std::env::var_os("HOME")
                .as_deref()
                .and_then(|home| super::native_claude::launcher(std::path::Path::new(home)))
                .map(|path| candidate(path, DiscoverySource::KnownInstallRoot))
        })
        .flatten();
    #[cfg(windows)]
    let native = (spec.executable == super::HarnessExecutable::Claude)
        .then(|| {
            std::env::var_os("LOCALAPPDATA")
                .as_deref()
                .and_then(|local| {
                    super::windows_claude::discover_windows_claude_desktop_bundle(
                        std::path::Path::new(local),
                    )
                })
                .map(|path| candidate(path, DiscoverySource::KnownInstallRoot))
        })
        .flatten();
    #[cfg(not(any(unix, windows)))]
    let native: Option<Candidate> = None;
    select_spec_candidates(spec, None, &path, &fallback, native.as_ref())
}

pub(crate) fn select_spec_candidates(
    spec: &KnownHarnessSpec,
    override_path: Option<&PathBuf>,
    path_candidates: &[Candidate],
    fallback_candidates: &[Candidate],
    native_claude: Option<&Candidate>,
) -> Vec<Candidate> {
    if let Some(override_path) = override_path {
        return validate_override_file(override_path)
            .ok()
            .map(|executable| vec![candidate(executable, DiscoverySource::Override)])
            .unwrap_or_default();
    }
    let mut seen_canonical = HashSet::new();
    let mut out = Vec::new();
    for item in path_candidates.iter().chain(fallback_candidates) {
        let matches_spec = expected_basenames(spec.executable).iter().any(|name| {
            basename_matches(&item.executable, name)
                && authentic_harness_file(&item.executable, name)
        });
        if !matches_spec {
            continue;
        }
        let dedup_key = item
            .executable
            .canonicalize()
            .unwrap_or_else(|_| item.executable.clone());
        if seen_canonical.insert(dedup_key) {
            out.push(item.clone());
        }
    }
    #[cfg(any(unix, windows))]
    if spec.executable == super::HarnessExecutable::Claude
        && let Some(native) = native_claude
    {
        let dedup_key = native
            .executable
            .canonicalize()
            .unwrap_or_else(|_| native.executable.clone());
        if seen_canonical.insert(dedup_key) {
            out.push(native.clone());
        }
    }
    #[cfg(not(any(unix, windows)))]
    let _ = native_claude;
    out
}

/// Resolves `name` (plus `.exe`/`.cmd`/`.bat` on Windows) strictly within local, non-UNC `PATH`
/// directories, verifying both each directory and the resolved executable stay on local storage.
pub fn find_local_executable_in_path(name: &str, path_var: Option<&OsStr>) -> Option<PathBuf> {
    if name.is_empty()
        || name.contains(['/', '\\', '\0'])
        || Path::new(name)
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return None;
    }
    #[cfg(windows)]
    let names: Vec<String> = if Path::new(name).extension().is_some() {
        vec![name.to_owned()]
    } else {
        vec![
            format!("{name}.exe"),
            format!("{name}.cmd"),
            format!("{name}.bat"),
            name.to_owned(),
        ]
    };
    #[cfg(not(windows))]
    let names = [name.to_owned()];
    path_roots_from(path_var)
        .into_iter()
        .flat_map(|dir| names.iter().map(move |file| dir.join(file)))
        .find_map(|candidate| resolve_local_file(&candidate))
}

pub(crate) fn path_candidates_for_basename(expected_basename: &str) -> Vec<PathBuf> {
    path_roots()
        .into_iter()
        .map(|root| root.join(expected_basename))
        .collect()
}

fn path_roots() -> Vec<PathBuf> {
    path_roots_from(std::env::var_os("PATH").as_deref())
}

pub(crate) fn path_roots_from(path: Option<&OsStr>) -> Vec<PathBuf> {
    let roots: Vec<PathBuf> = path
        .map(|path| std::env::split_paths(path).collect())
        .unwrap_or_default();
    bounded_path_roots(roots)
}

pub(crate) fn bounded_path_roots(roots: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    roots
        .into_iter()
        .filter_map(normalized_probe_root)
        .filter(|root| seen.insert(root.clone()))
        .collect()
}

fn normalized_probe_root(root: PathBuf) -> Option<PathBuf> {
    resolve_local_dir(&root)
}

pub(crate) fn known_install_roots(install_layout: InstallLayout) -> Vec<PathBuf> {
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
                let local = PathBuf::from(local_app_data);
                roots.push(local.join("pnpm"));
                roots.push(local.join("Volta").join("bin"));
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

pub(crate) fn scan_candidates_from_roots(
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
                authentic_harness_file(&executable, name).then(|| candidate(executable, source))
            })
        })
        .collect()
}
