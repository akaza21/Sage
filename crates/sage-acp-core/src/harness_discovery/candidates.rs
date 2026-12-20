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

pub(crate) fn production_present_candidates_with_overrides(
    specs: &[KnownHarnessSpec],
    overrides: &HashMap<String, PathBuf>,
) -> Vec<(&'static str, Candidate)> {
    production_candidate_lists_with_overrides(specs, overrides)
        .into_iter()
        .filter_map(|(id, list)| list.into_iter().next().map(|first| (id, first)))
        .collect()
}

fn native_claude_candidate() -> Option<Candidate> {
    let path = {
        #[cfg(unix)]
        {
            std::env::var_os("HOME")
                .as_deref()
                .and_then(|h| super::native_claude::launcher(Path::new(h)))
        }
        #[cfg(windows)]
        {
            std::env::var_os("LOCALAPPDATA").as_deref().and_then(|d| {
                super::windows_claude::discover_windows_claude_desktop_bundle(Path::new(d))
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            None
        }
    }?;
    Some(Candidate {
        executable: path,
        source: DiscoverySource::KnownInstallRoot,
    })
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
        path_roots_from(std::env::var_os("PATH").as_deref())
            .into_iter()
            .map(|r| (DiscoverySource::Path, r)),
    );
    let scan_known = |layout| {
        scan_candidates_from_roots(
            &names,
            known_install_roots(layout)
                .into_iter()
                .map(|r| (DiscoverySource::KnownInstallRoot, r)),
        )
    };
    let antigravity = scan_known(InstallLayout::Antigravity);
    let npm_global = scan_known(InstallLayout::NpmGlobal);
    let cursor_agent = scan_known(InstallLayout::CursorAgent);
    let native_claude = native_claude_candidate();
    specs
        .iter()
        .filter_map(|spec| {
            let fallback = match spec.install_layout {
                InstallLayout::Antigravity => &antigravity,
                InstallLayout::NpmGlobal => &npm_global,
                InstallLayout::CursorAgent => &cursor_agent,
            };
            let list = select_spec_candidates(
                spec,
                overrides.get(spec.id),
                &path,
                fallback,
                native_claude.as_ref(),
            );
            (!list.is_empty()).then_some((spec.id, list))
        })
        .collect()
}

pub(crate) fn production_candidates_for_spec(spec: &KnownHarnessSpec) -> Vec<Candidate> {
    let names = expected_basenames(spec.executable);
    let path = scan_candidates_from_roots(
        names,
        path_roots_from(std::env::var_os("PATH").as_deref())
            .into_iter()
            .map(|root| (DiscoverySource::Path, root)),
    );
    let fallback = scan_candidates_from_roots(
        names,
        known_install_roots(spec.install_layout)
            .into_iter()
            .map(|root| (DiscoverySource::KnownInstallRoot, root)),
    );
    let native = (spec.executable == super::HarnessExecutable::Claude)
        .then(native_claude_candidate)
        .flatten();
    select_spec_candidates(spec, None, &path, &fallback, native.as_ref())
}

fn push_unique(seen: &mut HashSet<PathBuf>, out: &mut Vec<Candidate>, item: &Candidate) {
    let key = item
        .executable
        .canonicalize()
        .unwrap_or_else(|_| item.executable.clone());
    if seen.insert(key) {
        out.push(item.clone());
    }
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
            .map(|executable| {
                vec![Candidate {
                    executable,
                    source: DiscoverySource::Override,
                }]
            })
            .unwrap_or_default();
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in path_candidates.iter().chain(fallback_candidates) {
        if expected_basenames(spec.executable).iter().any(|name| {
            basename_matches(&item.executable, name)
                && authentic_harness_file(&item.executable, name)
        }) {
            push_unique(&mut seen, &mut out, item);
        }
    }
    #[cfg(any(unix, windows))]
    if spec.executable == super::HarnessExecutable::Claude
        && let Some(native) = native_claude
    {
        push_unique(&mut seen, &mut out, native);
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
    path_roots_from(std::env::var_os("PATH").as_deref())
        .into_iter()
        .map(|root| root.join(expected_basename))
        .collect()
}

pub(crate) fn path_roots_from(path: Option<&OsStr>) -> Vec<PathBuf> {
    bounded_path_roots(path.into_iter().flat_map(std::env::split_paths))
}

pub(crate) fn bounded_path_roots(roots: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    roots
        .into_iter()
        .filter_map(|r| resolve_local_dir(&r))
        .filter(|r| seen.insert(r.clone()))
        .collect()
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
    let join = |base: Option<&OsStr>, rel: &str| base.map(|b| PathBuf::from(b).join(rel));
    let raw: Vec<PathBuf> = match install_layout {
        InstallLayout::Antigravity => [
            join(local_app_data, r"agy\bin"),
            join(user_profile, r".local\bin"),
        ]
        .into_iter()
        .flatten()
        .collect(),
        InstallLayout::CursorAgent => join(local_app_data, "cursor-agent").into_iter().collect(),
        InstallLayout::NpmGlobal => [
            join(user_profile, r".local\bin"),
            join(app_data, "npm"),
            join(local_app_data, "pnpm"),
            join(local_app_data, r"Volta\bin"),
            join(app_data, "pnpm"),
            join(user_profile, r".bun\bin"),
            join(user_profile, r".volta\bin"),
            join(user_profile, r"scoop\shims"),
            join(user_profile, r".cargo\bin"),
            join(user_profile, r".opencode\bin"),
        ]
        .into_iter()
        .flatten()
        .collect(),
    };
    dedup_local_roots(raw)
}

#[cfg(not(windows))]
pub(crate) fn known_install_roots_from_home(
    install_layout: InstallLayout,
    home: Option<&OsStr>,
) -> Vec<PathBuf> {
    let home_path = home.map(Path::new);
    let npm_prefix = std::env::var_os("NPM_CONFIG_PREFIX").map(PathBuf::from);
    let nvm_bins = home_path
        .map(super::unix_roots::discover_nvm_node_bins)
        .unwrap_or_default();
    let raw = super::unix_roots::unix_known_install_roots(
        install_layout,
        home_path,
        npm_prefix.as_deref(),
        &nvm_bins,
    );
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
            let root = resolve_local_dir(&root)?;
            seen.insert(root.clone()).then_some((source, root))
        })
        .flat_map(|(source, root)| {
            wanted_names.iter().filter_map(move |name| {
                let executable = root.join(name);
                authentic_harness_file(&executable, name)
                    .then_some(Candidate { executable, source })
            })
        })
        .collect()
}
