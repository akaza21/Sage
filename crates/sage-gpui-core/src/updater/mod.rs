//! Cross-OS desktop self-updater supporting GitHub Releases (`akaza21/Sage`) and
//! local staged build folders with mandatory SHA-256 verification and safe swap-on-quit.

pub mod apply;
pub mod archive;
pub mod feed;
pub mod handover;
mod local_feed;
mod receipt;
mod scripts;
pub mod staging;

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

pub const DEFAULT_GITHUB_RELEASE_URL: &str =
    "https://api.github.com/repos/akaza21/Sage/releases/latest";
pub const UPDATE_FEED_URL_ENV: &str = "SAGE_UPDATE_FEED_URL";
pub const UPDATE_DIR_ENV: &str = "SAGE_UPDATE_DIR";
pub const INSTALL_RECEIPT_FILE: &str = "desktop-update-install.json";
pub const UPDATE_SOURCE_FILE: &str = "desktop-update-source.json";
const MAX_HASHED_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_CONFIG_FILE_BYTES: u64 = 8 * 1024;
const HASH_BUF_BYTES: usize = 64 * 1024;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformAsset {
    WindowsX64Zip,
    MacOsTarGz,
    LinuxX64TarGz,
}

impl PlatformAsset {
    pub const fn current() -> Option<Self> {
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        {
            Some(Self::WindowsX64Zip)
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            Some(Self::MacOsTarGz)
        }
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            Some(Self::LinuxX64TarGz)
        }
        #[cfg(not(any(
            all(target_os = "windows", target_arch = "x86_64"),
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "linux", target_arch = "x86_64"),
        )))]
        {
            None
        }
    }

    pub const fn archive_name(self) -> &'static str {
        match self {
            Self::WindowsX64Zip => "sage-gpui-windows-x86_64.zip",
            Self::MacOsTarGz => "sage-gpui-macos.tar.gz",
            Self::LinuxX64TarGz => "sage-gpui-linux-x86_64.tar.gz",
        }
    }

    pub const fn binary_name(self) -> &'static str {
        match self {
            Self::WindowsX64Zip => "sage-gpui.exe",
            Self::MacOsTarGz | Self::LinuxX64TarGz => "sage-gpui",
        }
    }

    pub const fn is_zip(self) -> bool {
        matches!(self, Self::WindowsX64Zip)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateSource {
    GitHubRelease { api_url: String },
    LocalFolder(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentBuild {
    pub version: String,
    pub exe_path: PathBuf,
    pub exe_sha256: Option<String>,
}

impl CurrentBuild {
    pub fn detect() -> Self {
        let exe_path = std::env::current_exe().unwrap_or_default();
        let exe_sha256 = (!exe_path.as_os_str().is_empty())
            .then(|| sha256_file(&exe_path).ok())
            .flatten();
        Self {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            exe_path,
            exe_sha256,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfferLocation {
    RemoteUrl(String),
    LocalArchive(PathBuf),
    LocalBinary(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseOffer {
    pub version: String,
    pub label: String,
    pub location: OfferLocation,
    pub expected_sha256: String,
    pub expected_bytes: Option<u64>,
    pub release_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedHelper {
    pub path: PathBuf,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedUpdate {
    pub version: String,
    pub label: String,
    pub staged_dir: PathBuf,
    pub staged_binary: PathBuf,
    pub binary_sha256: String,
    pub helper_binaries: Vec<StagedHelper>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallReceipt {
    pub from_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_sha256: Option<String>,
    pub target_version: String,
    pub target_sha256: String,
    pub target_exe: String,
    pub staged_dir: String,
    pub started_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    UpToDate,
    NoPublishedRelease,
    Available(ReleaseOffer),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate,
    NoPublishedRelease,
    Available(ReleaseOffer),
    Downloading {
        label: String,
        downloaded: u64,
        total: Option<u64>,
    },
    ReadyToInstall {
        staged: StagedUpdate,
        error: Option<String>,
    },
    Applying {
        label: String,
    },
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStartupNotice {
    Succeeded {
        version: String,
    },
    Failed {
        target_version: String,
        detail: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    DisallowedUrl(String),
    Network(String),
    NoMatchingAsset(String),
    ChecksumMismatch { expected: String, actual: String },
    InvalidArchive(String),
    ReadOnlyInstall(String),
    Cancelled,
    Io(String),
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DisallowedUrl(msg) => write!(f, "Update URL rejected: {msg}"),
            Self::Network(msg) => write!(f, "Update download failed: {msg}"),
            Self::NoMatchingAsset(msg) => write!(f, "{msg}"),
            Self::ChecksumMismatch { expected, actual } => write!(
                f,
                "Update checksum mismatch (expected {}, got {})",
                short_hash(expected),
                short_hash(actual)
            ),
            Self::InvalidArchive(msg) => write!(f, "Invalid update package: {msg}"),
            Self::ReadOnlyInstall(msg) => write!(f, "{msg}"),
            Self::Cancelled => write!(f, "Update cancelled."),
            Self::Io(msg) => write!(f, "Update file error: {msg}"),
        }
    }
}

impl std::error::Error for UpdateError {}

impl From<std::io::Error> for UpdateError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateSourceConfig {
    local_dir: Option<String>,
}

pub fn short_hash(hex: &str) -> &str {
    hex.get(..8).unwrap_or(hex)
}

pub(super) fn verify_sha256(expected: &str, actual: &str) -> Result<(), UpdateError> {
    if expected.eq_ignore_ascii_case(actual) {
        Ok(())
    } else {
        Err(UpdateError::ChecksumMismatch {
            expected: expected.to_ascii_lowercase(),
            actual: actual.to_ascii_lowercase(),
        })
    }
}

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

pub fn is_hex_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn parse_semver_triple(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver_triple(current), parse_semver_triple(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

pub fn sha256_file(path: &Path) -> Result<String, UpdateError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; HASH_BUF_BYTES];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > MAX_HASHED_FILE_BYTES {
            return Err(UpdateError::InvalidArchive(
                "file exceeded 512 MiB checksum cap".to_owned(),
            ));
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

pub(crate) fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn load_local_update_dir(profile_dir: &Path) -> Option<String> {
    let path = profile_dir.join(UPDATE_SOURCE_FILE);
    if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
        return None;
    }
    let file = File::open(&path).ok()?;
    let mut raw = String::new();
    file.take(MAX_CONFIG_FILE_BYTES)
        .read_to_string(&mut raw)
        .ok()?;
    let cfg: UpdateSourceConfig = serde_json::from_str(&raw).ok()?;
    cfg.local_dir
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

pub fn save_local_update_dir(profile_dir: &Path, dir: Option<&str>) -> Result<(), UpdateError> {
    let path = profile_dir.join(UPDATE_SOURCE_FILE);
    if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(UpdateError::Io(
            "refusing symlinked update source config".to_owned(),
        ));
    }
    let cleaned = dir.map(str::trim).filter(|s| !s.is_empty());
    if cleaned.is_none() {
        let _ = fs::remove_file(&path);
        return Ok(());
    }
    let payload = serde_json::to_vec(&UpdateSourceConfig {
        local_dir: cleaned.map(str::to_owned),
    })
    .map_err(|e| UpdateError::Io(e.to_string()))?;
    write_file_atomic(&path, &payload)
}

pub fn resolve_update_source(profile_dir: &Path) -> UpdateSource {
    if let Some(dir) = std::env::var_os(UPDATE_DIR_ENV) {
        let trimmed = dir.to_string_lossy().trim().to_owned();
        if !trimmed.is_empty() {
            return UpdateSource::LocalFolder(PathBuf::from(trimmed));
        }
    }
    if let Some(url) = std::env::var_os(UPDATE_FEED_URL_ENV) {
        let trimmed = url.to_string_lossy().trim().to_owned();
        if !trimmed.is_empty() {
            return UpdateSource::GitHubRelease { api_url: trimmed };
        }
    }
    if let Some(saved) = load_local_update_dir(profile_dir) {
        return UpdateSource::LocalFolder(PathBuf::from(saved));
    }
    UpdateSource::GitHubRelease {
        api_url: DEFAULT_GITHUB_RELEASE_URL.to_owned(),
    }
}

pub(crate) fn write_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), UpdateError> {
    let parent = path
        .parent()
        .ok_or_else(|| UpdateError::Io("target path has no parent directory".to_owned()))?;
    fs::create_dir_all(parent)?;
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(UpdateError::Io(format!(
            "refusing symlinked path {}",
            path.display()
        )));
    }
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(
        ".{}.tmp.{}.{seq}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("sage"),
        std::process::id()
    ));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp)?;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    drop(file);
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}
