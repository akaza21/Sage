use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

pub use sage_acp_core::access_policy::{BRIDGE_PI_VERSION, Unavailable};
use sage_acp_core::release_version::characterise_against;
pub const SOURCE: &[u8] = include_bytes!("extension.mjs");
pub fn digest() -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(SOURCE)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) const RESOURCE: &str = "crates/sage-binding-pi/src/bridge/extension.mjs";

const PROFILE_COPY: &str = "extension.mjs";

const STAGED_COPY: &str = "extension.mjs.tmp";

const SWEEP_LIMIT: usize = 64;
static PROFILE_COPY_DIR: OnceLock<PathBuf> = OnceLock::new();
static RESOURCES: OnceLock<Option<PathBuf>> = OnceLock::new();

static COPY_WRITE: Mutex<()> = Mutex::new(());

pub fn use_profile_copy(resources: Option<PathBuf>, dir: PathBuf) {
    start_profile_copy(RESOURCES.get_or_init(|| resources).clone(), dir);
}

#[cfg(any(test, debug_assertions))]
pub fn checkout_root() -> Option<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .map(Path::to_path_buf)
}

#[cfg(not(any(test, debug_assertions)))]
pub fn checkout_root() -> Option<PathBuf> {
    None
}

pub(crate) fn start_profile_copy(resources: Option<PathBuf>, dir: PathBuf) {
    let dir = PROFILE_COPY_DIR.get_or_init(|| dir);
    if resources.is_some_and(|root| std::fs::symlink_metadata(root.join(RESOURCE)).is_ok()) {
        return;
    }
    sweep_staged(dir);
    if let Err(error) = write_profile_copy(dir) {
        tracing::warn!(?error, "the Pi bridge profile copy was not written");
    }
}

fn sweep_staged(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.take(SWEEP_LIMIT).flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("extension.mjs.") && name.ends_with(".tmp") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

pub fn installed(version: &str) -> Result<PathBuf, Unavailable> {
    installed_with(version, resource_root(), profile_copy_dir())
}

pub(crate) fn profile_copy_dir() -> Option<&'static Path> {
    PROFILE_COPY_DIR.get().map(PathBuf::as_path)
}

pub(crate) fn installed_with(
    version: &str,
    resources: Option<PathBuf>,
    profile_copy: Option<&Path>,
) -> Result<PathBuf, Unavailable> {
    if !characterise_against(version, BRIDGE_PI_VERSION).runs_tested_features() {
        return Err(Unavailable::UnsupportedVersion);
    }
    locate(resources, profile_copy)
}

pub(crate) fn locate(
    resources: Option<PathBuf>,
    profile_copy: Option<&Path>,
) -> Result<PathBuf, Unavailable> {
    match resources.ok_or(Unavailable::Missing).and_then(bundled) {
        Err(Unavailable::Missing) => {
            let dir = profile_copy.ok_or(Unavailable::Missing)?;
            let path = dir.join(PROFILE_COPY);
            match matches_install(dir, &path) {
                Ok(()) => Ok(path),
                Err(_) => write_profile_copy(dir),
            }
        }
        found => found,
    }
}

fn bundled(root: PathBuf) -> Result<PathBuf, Unavailable> {
    let path = root.join(RESOURCE);
    let directory = path.parent().ok_or(Unavailable::Missing)?;
    let (Ok(directory), Ok(root)) = (directory.canonicalize(), root.canonicalize()) else {
        return Err(Unavailable::Missing);
    };
    if !directory.starts_with(root) {
        return Err(Unavailable::Modified);
    }
    matches_install(&directory, &path).map(|()| path)
}

fn resource_root() -> Option<PathBuf> {
    if let Some(resources) = RESOURCES.get() {
        return resources.clone();
    }
    #[cfg(any(test, debug_assertions))]
    {
        checkout_root()
    }
    #[cfg(not(any(test, debug_assertions)))]
    {
        tracing::error!("Pi bridge queried before use_profile_copy initialized resources");
        None
    }
}

fn write_profile_copy(dir: &Path) -> Result<PathBuf, Unavailable> {
    let _writing = COPY_WRITE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    std::fs::create_dir_all(dir).map_err(|_| Unavailable::Missing)?;
    let path = dir.join(PROFILE_COPY);
    if matches_install(dir, &path).is_ok() {
        return Ok(path);
    }
    let staged = dir.join(STAGED_COPY);
    let _ = std::fs::remove_file(&staged);
    let written = std::fs::File::create_new(&staged)
        .and_then(|mut file| file.write_all(SOURCE).and_then(|()| file.sync_all()))
        .and_then(|()| std::fs::rename(&staged, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&staged);
        return Err(Unavailable::Missing);
    }
    matches_install(dir, &path).map(|()| path)
}

pub(crate) fn matches_install(root: &Path, path: &Path) -> Result<(), Unavailable> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(Unavailable::Missing);
        }
        Err(_) => return Err(Unavailable::Modified),
    };
    let root = root.canonicalize().map_err(|_| Unavailable::Missing)?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() != SOURCE.len() as u64 {
        return Err(Unavailable::Modified);
    }
    let canonical = path.canonicalize().map_err(|_| Unavailable::Modified)?;
    if canonical.parent() != Some(root.as_path()) {
        return Err(Unavailable::Modified);
    }
    let file = std::fs::File::open(path).map_err(|_| Unavailable::Modified)?;
    let bytes = sage_core::bounded_read::read_capped(file, SOURCE.len() as u64)
        .map_err(|_| Unavailable::Modified)?;
    if bytes.as_deref() == Some(SOURCE) {
        Ok(())
    } else {
        Err(Unavailable::Modified)
    }
}
