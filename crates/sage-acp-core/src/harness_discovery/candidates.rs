use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use super::{
    DiscoverySource, KNOWN_INSTALL_ROOT_CAP, KnownHarnessSpec,
    npm_package::installed_program,
    validation::{
        authentic_harness_file, expected_basenames, is_local_probe_root, resolve_local_dir,
        resolve_local_file, validate_override_file,
    },
};

#[derive(Clone)]
pub(crate) struct Candidate {
    pub executable: PathBuf,
    pub source: DiscoverySource,
}

static LOOK_FOR_INSTALLED: AtomicBool = AtomicBool::new(false);

/// Lets this process find the agent programs installed on the machine. Only the app calls it, so
/// a test sees no agent but those it names itself.
pub fn look_for_installed_harnesses() {
    LOOK_FOR_INSTALLED.store(true, Ordering::Relaxed);
}

pub(crate) fn looks_for_installed_harnesses() -> bool {
    LOOK_FOR_INSTALLED.load(Ordering::Relaxed)
}

fn native_claude_candidate() -> Option<Candidate> {
    #[cfg(unix)]
    let path = std::env::var_os("HOME")
        .as_deref()
        .and_then(|home| super::native_claude::launcher(Path::new(home)));
    #[cfg(windows)]
    let path = std::env::var_os("LOCALAPPDATA")
        .zip(std::env::var_os("APPDATA"))
        .and_then(|(local, roaming)| {
            super::windows_claude::discover_windows_claude_desktop_bundle(
                Path::new(&local),
                Path::new(&roaming),
            )
        });
    #[cfg(not(any(unix, windows)))]
    let path: Option<PathBuf> = None;
    path.map(|path| candidate(path, DiscoverySource::KnownInstallRoot))
}

fn candidate(launcher: PathBuf, source: DiscoverySource) -> Candidate {
    Candidate {
        executable: installed_program(launcher),
        source,
    }
}

pub(crate) fn production_present_candidates_with_overrides(
    specs: &[KnownHarnessSpec],
    overrides: &HashMap<String, PathBuf>,
) -> Vec<(&'static str, Candidate)> {
    let found = installed_candidates(specs);
    specs
        .iter()
        .filter_map(|spec| {
            let first = overrides
                .get(spec.id)
                .and_then(|path| validate_override_file(path).ok())
                .map(|path| candidate(path, DiscoverySource::Override))
                .or_else(|| spec_candidates(spec, &found).into_iter().next())?;
            Some((spec.id, first))
        })
        .collect()
}

pub(crate) fn production_candidates_for_spec(spec: &KnownHarnessSpec) -> Vec<Candidate> {
    spec_candidates(spec, &installed_candidates(std::slice::from_ref(spec)))
}

/// Every agent program in the `PATH` folders, then the known install folders, then the copy a
/// native Claude install keeps.
pub(crate) fn installed_candidates(specs: &[KnownHarnessSpec]) -> Vec<Candidate> {
    if !looks_for_installed_harnesses() {
        return Vec::new();
    }
    let on_path = path_roots()
        .into_iter()
        .map(|root| (DiscoverySource::Path, root));
    let known = known_install_roots()
        .into_iter()
        .filter_map(normalized_probe_root)
        .map(|root| (DiscoverySource::KnownInstallRoot, root));
    let mut seen = HashSet::new();
    on_path
        .chain(known)
        .filter(|(_, root)| seen.insert(root.clone()))
        .flat_map(|(source, root)| {
            specs
                .iter()
                .flat_map(|spec| expected_basenames(spec.executable))
                .map(move |name| (source, root.join(name)))
        })
        .filter(|(_, launcher)| launcher.is_file())
        .map(|(source, launcher)| candidate(launcher, source))
        .chain(native_claude_candidate())
        .collect()
}

fn spec_candidates(spec: &KnownHarnessSpec, found: &[Candidate]) -> Vec<Candidate> {
    let mut seen = HashSet::new();
    found
        .iter()
        .filter(|item| {
            expected_basenames(spec.executable)
                .iter()
                .any(|name| authentic_harness_file(&item.executable, name))
        })
        .filter(|item| {
            let program = item.executable.canonicalize();
            seen.insert(program.unwrap_or_else(|_| item.executable.clone()))
        })
        .cloned()
        .collect()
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

pub(crate) fn known_install_roots() -> Vec<PathBuf> {
    if !looks_for_installed_harnesses() {
        return Vec::new();
    }
    #[cfg(windows)]
    {
        known_install_roots_from_windows_env(
            std::env::var_os("USERPROFILE").as_deref(),
            std::env::var_os("APPDATA").as_deref(),
            std::env::var_os("LOCALAPPDATA").as_deref(),
        )
    }
    #[cfg(not(windows))]
    {
        known_install_roots_from_home(std::env::var_os("HOME").as_deref())
    }
}

#[cfg(windows)]
fn known_install_roots_from_windows_env(
    user_profile: Option<&OsStr>,
    app_data: Option<&OsStr>,
    local_app_data: Option<&OsStr>,
) -> Vec<PathBuf> {
    let raw = [
        (user_profile, r".local\bin"),
        (app_data, "npm"),
        (local_app_data, "pnpm"),
        (local_app_data, r"pnpm\bin"),
        (local_app_data, r"Yarn\bin"),
        (local_app_data, r"Microsoft\WinGet\Links"),
        (local_app_data, r"Volta\bin"),
        (app_data, "pnpm"),
        (user_profile, r".bun\bin"),
        (user_profile, r".volta\bin"),
        (user_profile, r"scoop\shims"),
        (user_profile, r".cargo\bin"),
        (user_profile, r".opencode\bin"),
        (app_data, r"fnm\aliases\default"),
        (local_app_data, r"agy\bin"),
        (local_app_data, "cursor-agent"),
    ]
    .into_iter()
    .filter_map(|(base, folder)| Some(Path::new(base?).join(folder)))
    .collect();
    dedup_local_roots(raw)
}

#[cfg(not(windows))]
fn known_install_roots_from_home(home: Option<&OsStr>) -> Vec<PathBuf> {
    let home_path = home.map(Path::new);
    let npm_prefix = std::env::var_os("NPM_CONFIG_PREFIX").map(PathBuf::from);
    let nvm_bins = home_path
        .map(super::unix_roots::discover_nvm_node_bins)
        .unwrap_or_default();
    let raw =
        super::unix_roots::unix_known_install_roots(home_path, npm_prefix.as_deref(), &nvm_bins);
    dedup_local_roots(raw)
}

fn dedup_local_roots(raw: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    raw.into_iter()
        .filter(|root| is_local_probe_root(root) && seen.insert(root.clone()))
        .take(KNOWN_INSTALL_ROOT_CAP)
        .collect()
}
