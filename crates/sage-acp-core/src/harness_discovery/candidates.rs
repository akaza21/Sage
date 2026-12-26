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
        .filter_map(|root| resolve_local_dir(&root))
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
    let suffixes: &[&str] = if cfg!(windows) && Path::new(name).extension().is_none() {
        &[".exe", ".cmd", ".bat", ""]
    } else {
        &[""]
    };
    path_roots_from(path_var)
        .into_iter()
        .flat_map(|dir| {
            suffixes
                .iter()
                .map(move |suffix| dir.join(format!("{name}{suffix}")))
        })
        .find_map(|candidate| resolve_local_file(&candidate))
}

pub fn path_candidates_for_basename(expected_basename: &str) -> Vec<PathBuf> {
    path_roots()
        .into_iter()
        .map(|root| root.join(expected_basename))
        .collect()
}

fn path_roots() -> Vec<PathBuf> {
    path_roots_from(std::env::var_os("PATH").as_deref())
}

fn path_roots_from(path: Option<&OsStr>) -> Vec<PathBuf> {
    bounded_path_roots(path.into_iter().flat_map(std::env::split_paths))
}

pub(crate) fn bounded_path_roots(roots: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    roots
        .into_iter()
        .filter_map(|root| resolve_local_dir(&root))
        .filter(|root| seen.insert(root.clone()))
        .collect()
}

pub(crate) fn known_install_roots() -> Vec<PathBuf> {
    if !looks_for_installed_harnesses() {
        return Vec::new();
    }
    #[cfg(windows)]
    let raw = env_folders(&[
        ("USERPROFILE", r".local\bin"),
        ("APPDATA", "npm"),
        ("LOCALAPPDATA", "pnpm"),
        ("LOCALAPPDATA", r"pnpm\bin"),
        ("LOCALAPPDATA", r"Yarn\bin"),
        ("LOCALAPPDATA", r"Microsoft\WinGet\Links"),
        ("LOCALAPPDATA", r"Volta\bin"),
        ("APPDATA", "pnpm"),
        ("USERPROFILE", r".bun\bin"),
        ("USERPROFILE", r".volta\bin"),
        ("USERPROFILE", r"scoop\shims"),
        ("USERPROFILE", r".cargo\bin"),
        ("USERPROFILE", r".opencode\bin"),
        ("APPDATA", r"fnm\aliases\default"),
        ("LOCALAPPDATA", r"agy\bin"),
        ("LOCALAPPDATA", "cursor-agent"),
    ]);
    #[cfg(not(windows))]
    let raw = super::unix_roots::from_environment(super::unix_roots::unix_known_install_roots);
    let mut seen = HashSet::new();
    raw.into_iter()
        .filter(|root| is_local_probe_root(root) && seen.insert(root.clone()))
        .take(KNOWN_INSTALL_ROOT_CAP)
        .collect()
}

#[cfg(windows)]
pub(crate) fn env_folders(folders: &[(&str, &str)]) -> Vec<PathBuf> {
    let folder = |(variable, folder): &(&str, &str)| {
        Some(PathBuf::from(std::env::var_os(variable)?).join(folder))
    };
    folders.iter().filter_map(folder).collect()
}
