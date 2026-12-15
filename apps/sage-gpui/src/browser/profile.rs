//! Persistent & ephemeral Chromium `--user-data-dir` profile locking and stale cleanup (`BP-0`).

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

use uuid::Uuid;

pub const PROFILE_LOCK_FALLBACK_TOAST: &str =
    "Another Sage window is using the browser profile; this window's tabs won't stay signed in.";

const PROFILE_LOCK_FILENAME: &str = ".sage-browser-profile.lock";
const MAX_STALE_SWEEP_ENTRIES: usize = 512;
const STALE_PROFILE_AGE: Duration = Duration::from_secs(3600);
const PROFILE_CLEANUP_ATTEMPTS: usize = 6;
const PROFILE_CLEANUP_RETRY_DELAY: Duration = Duration::from_millis(40);

/// Prepared Chromium `--user-data-dir` (persistent with OS lock, or ephemeral temp fallback).
pub struct PreparedProfile {
    pub dir: PathBuf,
    pub ephemeral: bool,
    pub(super) lock: Option<File>,
}

impl PreparedProfile {
    pub(super) fn into_parts(mut self) -> (PathBuf, bool, Option<File>) {
        let dir = std::mem::take(&mut self.dir);
        let ephemeral = self.ephemeral;
        self.ephemeral = false;
        let lock = self.lock.take();
        (dir, ephemeral, lock)
    }
}

impl Drop for PreparedProfile {
    fn drop(&mut self) {
        if self.ephemeral && !self.dir.as_os_str().is_empty() {
            remove_profile_dir_retry(&self.dir);
        }
        let _ = self.lock.take();
    }
}

pub(super) fn remove_profile_dir_retry(path: &Path) {
    if path.as_os_str().is_empty() {
        return;
    }
    for attempt in 0..PROFILE_CLEANUP_ATTEMPTS {
        match std::fs::remove_dir_all(path) {
            Ok(()) => return,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) if attempt + 1 < PROFILE_CLEANUP_ATTEMPTS => {
                std::thread::sleep(PROFILE_CLEANUP_RETRY_DELAY);
            }
            Err(_) => return,
        }
    }
}

pub(super) fn sweep_stale_profiles() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in entries.take(MAX_STALE_SWEEP_ENTRIES).flatten() {
        if !entry.file_name().to_string_lossy().starts_with("sage-cdp-")
            || !entry.file_type().is_ok_and(|ft| ft.is_dir())
        {
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > STALE_PROFILE_AGE);
        if stale {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn create_profile_dir(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .map_err(|e| format!("Failed to create browser profile: {e}"))
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(path).map_err(|e| format!("Failed to create browser profile: {e}"))
    }
}

pub(super) fn prepare_ephemeral_profile() -> Result<PreparedProfile, String> {
    let dir = std::env::temp_dir().join(format!("sage-cdp-{}", Uuid::new_v4()));
    create_profile_dir(&dir)?;
    Ok(PreparedProfile {
        dir,
        ephemeral: true,
        lock: None,
    })
}

/// Acquires an exclusive lock on `preferred/.sage-browser-profile.lock` for persistent cookies,
/// or falls back to a clean ephemeral temp profile (`ephemeral_fallback == true`) if locked by
/// another Sage window.
pub fn prepare_browser_profile(preferred: &Path) -> Result<(PreparedProfile, bool), String> {
    create_profile_dir(preferred)?;
    let lock_path = preferred.join(PROFILE_LOCK_FILENAME);
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("Failed to open browser profile lock: {e}"))?;
    match file.try_lock() {
        Ok(()) => Ok((
            PreparedProfile {
                dir: preferred.to_path_buf(),
                ephemeral: false,
                lock: Some(file),
            },
            false,
        )),
        Err(TryLockError::WouldBlock) => Ok((prepare_ephemeral_profile()?, true)),
        Err(TryLockError::Error(e)) => {
            Err(format!("Failed to lock browser profile directory: {e}"))
        }
    }
}
