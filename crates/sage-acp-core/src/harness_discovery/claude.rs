use std::{
    fs,
    io::{BufReader, Read},
    path::{Path, PathBuf},
};

use sage_core::bounded_read::read_capped;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{
    ProbeLimits,
    candidates::{bounded_path_roots, path_candidates_for_basename},
    parsing::version_numbers,
    validation::authentic_harness_file,
    version_probe::run_version_command,
};

const PACKAGE_JSON_BYTES_MAX: u64 = 64 * 1024;
const HASHED_FILE_BYTES_MAX: u64 = 512 * 1024 * 1024;
const DIGEST_CACHE_BYTES_MAX: u64 = 16 * 1024;
const DIGEST_CACHE_ENTRIES_MAX: usize = 32;

pub(crate) fn npm_global_roots() -> Vec<PathBuf> {
    if !super::candidates::looks_for_installed_harnesses() {
        return Vec::new();
    }
    #[cfg(windows)]
    {
        let mut roots = super::candidates::known_install_roots();
        for root in bounded_path_roots(super::candidates::env_folders(&[
            ("NPM_CONFIG_PREFIX", ""),
            ("LOCALAPPDATA", r"pnpm\global\5"),
            ("APPDATA", r"pnpm\global\5"),
            ("USERPROFILE", r".bun\install\global"),
        ])) {
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        roots
    }
    #[cfg(not(windows))]
    super::unix_roots::from_environment(super::unix_roots::unix_npm_global_roots)
}

pub(crate) fn discover_node_matching(
    paths: Vec<PathBuf>,
    limits: ProbeLimits,
    predicate: impl Fn(&str) -> bool,
) -> Option<(PathBuf, String)> {
    let mut fallback = None;
    for path in paths {
        if !authentic_harness_file(&path, NODE) {
            continue;
        }
        let Some(output) = run_version_command(&path, &[], limits) else {
            continue;
        };
        let Some(version) =
            parse_node_version(&output.stdout).or_else(|| parse_node_version(&output.stderr))
        else {
            continue;
        };
        if predicate(&version) {
            return Some((path, version));
        }
        if fallback.is_none() {
            fallback = Some((path, version));
        }
    }
    fallback
}

pub fn node_candidates() -> Vec<PathBuf> {
    #[cfg(windows)]
    let installed = super::candidates::env_folders(&[
        ("ProgramFiles", "nodejs"),
        ("LOCALAPPDATA", r"Volta\bin"),
        ("USERPROFILE", r".volta\bin"),
        ("NVM_SYMLINK", ""),
    ]);
    #[cfg(not(windows))]
    let installed = super::unix_roots::from_environment(|home, _, nvm_bins| {
        super::unix_roots::unix_node_candidate_roots(home, nvm_bins)
    });
    let mut seen = std::collections::HashSet::new();
    let installed = bounded_path_roots(installed).into_iter();
    path_candidates_for_basename(NODE)
        .into_iter()
        .chain(installed.map(|root| root.join(NODE)))
        .filter(|path| seen.insert(path.clone()))
        .collect()
}

const NODE: &str = if cfg!(windows) { "node.exe" } else { "node" };

fn parse_node_version(output: &super::version_probe::StreamOutput) -> Option<String> {
    let raw = std::str::from_utf8(&output.bytes).ok()?.trim();
    let version = raw.strip_prefix('v')?;
    valid_semver(version).then(|| version.to_owned())
}

pub(crate) fn read_json(path: &Path) -> Option<Value> {
    let bytes = read_capped(fs::File::open(path).ok()?, PACKAGE_JSON_BYTES_MAX).ok()??;
    serde_json::from_slice(&bytes).ok()
}

pub(crate) fn required_package_text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| valid_semver(value))
        .map(str::to_owned)
}

fn valid_semver(value: &str) -> bool {
    version_numbers::<u64>(value).is_some()
}

pub fn sha256_file(path: &Path) -> Option<String> {
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;

        fs::OpenOptions::new()
            .read(true)
            .share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ)
            .open(path)
            .ok()?
    };
    #[cfg(not(windows))]
    let file = fs::File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    if !(1..=HASHED_FILE_BYTES_MAX).contains(&length) {
        return None;
    }
    let mut hash = Sha256::new();
    let mut contents = BufReader::with_capacity(64 * 1024, file.take(length + 1));
    let read = std::io::copy(&mut contents, &mut hash).ok()?;
    (read == length).then(|| format!("{:x}", hash.finalize()))
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct DigestCache {
    entries: Vec<DigestCacheEntry>,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct FileStamp {
    path: PathBuf,
    length: u64,
    modified_seconds: u64,
    modified_nanos: u32,
}

#[derive(Debug, Deserialize, Serialize)]
struct DigestCacheEntry {
    #[serde(flatten)]
    file: FileStamp,
    digest: String,
}

pub fn cached_sha256_file(path: &Path) -> Option<String> {
    let cache_path = digest_cache_path()?;
    digest_with_cache(path, &cache_path)
}

fn digest_cache_path() -> Option<PathBuf> {
    const FILE: &str = "claude-digest-cache-v1.json";
    if let Some(root) = std::env::var_os("SAGE_DISPOSABLE_PROFILE_ROOT") {
        return Some(PathBuf::from(root).join("durable").join(FILE));
    }
    if let Some(root) = sage_core::profile_dir::profile_dir_from_env().ok()? {
        return Some(root.join(FILE));
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        return Some(PathBuf::from(home).join("Library/Caches/Sage").join(FILE));
    }
    let root = std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
    Some(root.join("Sage").join(FILE))
}

fn digest_with_cache(path: &Path, cache_path: &Path) -> Option<String> {
    let path = path.canonicalize().ok()?;
    let metadata = path.metadata().ok()?;
    let modified = metadata.modified().ok()?;
    let modified = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    let file = FileStamp {
        path,
        length: metadata.len(),
        modified_seconds: modified.as_secs(),
        modified_nanos: modified.subsec_nanos(),
    };
    if !(1..=HASHED_FILE_BYTES_MAX).contains(&file.length) {
        return None;
    }
    let mut cache = read_digest_cache(cache_path).unwrap_or_default();
    if let Some(entry) = cache.entries.iter().find(|entry| entry.file == file) {
        return Some(entry.digest.clone());
    }
    let digest = sha256_file(&file.path)?;
    cache.entries.retain(|entry| entry.file.path != file.path);
    cache.entries.push(DigestCacheEntry {
        file,
        digest: digest.clone(),
    });
    let surplus = cache.entries.len().saturating_sub(DIGEST_CACHE_ENTRIES_MAX);
    cache.entries.drain(..surplus);
    write_digest_cache(cache_path, &cache);
    Some(digest)
}

fn read_digest_cache(path: &Path) -> Option<DigestCache> {
    let bytes = read_capped(fs::File::open(path).ok()?, DIGEST_CACHE_BYTES_MAX).ok()??;
    serde_json::from_slice(&bytes).ok()
}

fn write_digest_cache(path: &Path, cache: &DigestCache) {
    if let Some(parent) = path.parent()
        && let Ok(bytes) = serde_json::to_vec(cache)
        && bytes.len() as u64 <= DIGEST_CACHE_BYTES_MAX
        && fs::create_dir_all(parent).is_ok()
    {
        let _ = fs::write(path, bytes);
    }
}
