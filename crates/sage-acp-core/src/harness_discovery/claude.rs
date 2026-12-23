use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{
    ProbeLimits,
    candidates::{bounded_path_roots, path_candidates_for_basename},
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
        let mut roots = super::candidates::known_install_roots(super::InstallLayout::NpmGlobal);
        let mut extra = Vec::new();
        if let Some(prefix) = std::env::var_os("NPM_CONFIG_PREFIX") {
            extra.push(PathBuf::from(prefix));
        }
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            extra.push(
                PathBuf::from(local_app_data)
                    .join("pnpm")
                    .join("global")
                    .join("5"),
            );
        }
        if let Some(app_data) = std::env::var_os("APPDATA") {
            extra.push(
                PathBuf::from(app_data)
                    .join("pnpm")
                    .join("global")
                    .join("5"),
            );
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            extra.push(
                PathBuf::from(profile)
                    .join(".bun")
                    .join("install")
                    .join("global"),
            );
        }
        for root in bounded_path_roots(extra) {
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        roots
    }
    #[cfg(not(windows))]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let npm_prefix = std::env::var_os("NPM_CONFIG_PREFIX").map(PathBuf::from);
        let nvm_bins = home
            .as_deref()
            .map(super::unix_roots::discover_nvm_node_bins)
            .unwrap_or_default();
        super::unix_roots::unix_npm_global_roots(home.as_deref(), npm_prefix.as_deref(), &nvm_bins)
    }
}

pub(crate) fn discover_node_matching(
    paths: Vec<PathBuf>,
    limits: ProbeLimits,
    predicate: impl Fn(&str) -> bool,
) -> Option<(PathBuf, String)> {
    let mut fallback = None;
    for path in paths {
        if !authentic_harness_file(&path, node_basename()) {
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
    let mut candidates = path_candidates_for_basename(node_basename());
    #[cfg(windows)]
    {
        let mut extra_roots = Vec::new();
        if let Some(program_files) = std::env::var_os("ProgramFiles") {
            extra_roots.push(PathBuf::from(program_files).join("nodejs"));
        }
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            extra_roots.push(PathBuf::from(local_app_data).join("Volta").join("bin"));
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            extra_roots.push(PathBuf::from(profile).join(".volta").join("bin"));
        }
        if let Some(nvm) = std::env::var_os("NVM_SYMLINK") {
            extra_roots.push(PathBuf::from(nvm));
        }
        for root in bounded_path_roots(extra_roots) {
            candidates.push(root.join(node_basename()));
        }
    }
    #[cfg(not(windows))]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let nvm_bins = home
            .as_deref()
            .map(super::unix_roots::discover_nvm_node_bins)
            .unwrap_or_default();
        let extra_roots = super::unix_roots::unix_node_candidate_roots(home.as_deref(), &nvm_bins);
        for root in bounded_path_roots(extra_roots) {
            candidates.push(root.join(node_basename()));
        }
    }
    first_occurrences(candidates)
}

fn first_occurrences(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    paths
        .into_iter()
        .filter(|path| seen.insert(path.clone()))
        .collect()
}

#[cfg(windows)]
fn node_basename() -> &'static str {
    "node.exe"
}
#[cfg(not(windows))]
fn node_basename() -> &'static str {
    "node"
}

fn parse_node_version(output: &super::version_probe::StreamOutput) -> Option<String> {
    let raw = std::str::from_utf8(&output.bytes).ok()?.trim();
    let version = raw.strip_prefix('v')?;
    valid_semver(version).then(|| version.to_owned())
}

pub(crate) fn read_json(path: &Path) -> Option<Value> {
    let metadata = path.metadata().ok()?;
    if metadata.len() > PACKAGE_JSON_BYTES_MAX {
        return None;
    }
    let bytes =
        sage_core::bounded_read::read_capped(fs::File::open(path).ok()?, PACKAGE_JSON_BYTES_MAX)
            .ok()??;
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
    let mut parts = value.split('.');
    valid_text(value)
        && parts.next().is_some_and(valid_component)
        && parts.next().is_some_and(valid_component)
        && parts.next().is_some_and(valid_component)
        && parts.next().is_none()
}

fn valid_component(value: &str) -> bool {
    !value.is_empty() && value.len() <= 10 && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn valid_text(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && !value.contains('\0')
}

pub(crate) fn sha256_file(path: &Path) -> Option<String> {
    #[cfg(windows)]
    let mut file = {
        use std::os::windows::fs::OpenOptionsExt;

        fs::OpenOptions::new()
            .read(true)
            .share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ)
            .open(path)
            .ok()?
    };
    #[cfg(not(windows))]
    let mut file = fs::File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if metadata.len() > HASHED_FILE_BYTES_MAX || metadata.len() == 0 {
        return None;
    }
    let mut hash = Sha256::new();
    let mut bytes = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        bytes = bytes.checked_add(read as u64)?;
        if bytes > metadata.len() || bytes > HASHED_FILE_BYTES_MAX {
            return None;
        }
        hash.update(&buffer[..read]);
    }
    (bytes == metadata.len()).then(|| format!("{:x}", hash.finalize()))
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct DigestCache {
    entries: Vec<DigestCacheEntry>,
}

#[derive(Debug, Deserialize, Serialize)]
struct DigestCacheEntry {
    path: PathBuf,
    length: u64,
    modified_seconds: u64,
    modified_nanos: u32,
    digest: String,
}

pub fn cached_sha256_file(path: &Path) -> Option<String> {
    let cache_path = digest_cache_path()?;
    digest_with_cache(path, &cache_path, sha256_file)
}

fn digest_cache_path() -> Option<PathBuf> {
    if let Some(root) = std::env::var_os("SAGE_DISPOSABLE_PROFILE_ROOT") {
        return Some(
            PathBuf::from(root)
                .join("durable")
                .join("claude-digest-cache-v1.json"),
        );
    }
    if let Some(root) = sage_core::profile_dir::profile_dir_from_env().ok()? {
        return Some(root.join("claude-digest-cache-v1.json"));
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        return Some(PathBuf::from(home).join("Library/Caches/Sage/claude-digest-cache-v1.json"));
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| Some(std::env::temp_dir()))
        .map(|root| root.join("Sage").join("claude-digest-cache-v1.json"))
}

fn digest_with_cache(
    path: &Path,
    cache_path: &Path,
    hash: impl FnOnce(&Path) -> Option<String>,
) -> Option<String> {
    let path = path.canonicalize().ok()?;
    let metadata = path.metadata().ok()?;
    if metadata.len() == 0 || metadata.len() > HASHED_FILE_BYTES_MAX {
        return None;
    }
    let modified = metadata
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    let length = metadata.len();
    let modified_seconds = modified.as_secs();
    let modified_nanos = modified.subsec_nanos();
    let mut cache = read_digest_cache(cache_path);
    if let Some(entry) = cache.entries.iter().find(|entry| {
        entry.path == path
            && entry.length == length
            && entry.modified_seconds == modified_seconds
            && entry.modified_nanos == modified_nanos
    }) {
        return Some(entry.digest.clone());
    }
    let digest = hash(&path)?;
    cache.entries.retain(|entry| entry.path != path);
    cache.entries.push(DigestCacheEntry {
        path,
        length,
        modified_seconds,
        modified_nanos,
        digest: digest.clone(),
    });
    if cache.entries.len() > DIGEST_CACHE_ENTRIES_MAX {
        cache
            .entries
            .drain(0..cache.entries.len() - DIGEST_CACHE_ENTRIES_MAX);
    }
    write_digest_cache(cache_path, &cache);
    Some(digest)
}

fn read_digest_cache(path: &Path) -> DigestCache {
    let Ok(metadata) = path.metadata() else {
        return DigestCache::default();
    };
    if metadata.len() > DIGEST_CACHE_BYTES_MAX {
        return DigestCache::default();
    }
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_digest_cache(path: &Path, cache: &DigestCache) {
    let Some(parent) = path.parent() else {
        return;
    };
    let Ok(bytes) = serde_json::to_vec(cache) else {
        return;
    };
    if bytes.len() as u64 > DIGEST_CACHE_BYTES_MAX {
        return;
    }
    if fs::create_dir_all(parent).is_ok() {
        let _ = fs::write(path, bytes);
    }
}
