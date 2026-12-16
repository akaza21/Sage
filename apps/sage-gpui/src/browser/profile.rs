//! Persistent & ephemeral Chromium `--user-data-dir` profile locking and stale cleanup (`BP-0`).

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value, json};
use uuid::Uuid;

pub const PROFILE_LOCK_FALLBACK_TOAST: &str =
    "Another Sage window is using the browser profile; this window's tabs won't stay signed in.";
pub const LEGACY_PROFILE_RESET_TOAST: &str = "Browser sign-ins were reset for improved security.";

/// Safely removes a pre-Wave-37 legacy `<parent>/browser-profile` directory on first launch when
/// `profile_dir` is `<parent>/profile` (`Y10`). Refuses symlinks/junctions; returns `true` if a
/// legacy directory was actually removed so the UI can notify the user once.
pub fn cleanup_legacy_sibling_browser_profile(profile_dir: &Path) -> bool {
    if profile_dir.file_name().and_then(|n| n.to_str()) != Some("profile") {
        return false;
    }
    let Some(parent) = profile_dir.parent() else {
        return false;
    };
    let legacy = parent.join("browser-profile");
    let Ok(meta) = std::fs::symlink_metadata(&legacy) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return false;
    }
    remove_profile_dir_retry(&legacy);
    !legacy.exists()
}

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

fn set_nested_bool(root: &mut Map<String, Value>, section: &str, key: &str, val: bool) {
    if !root.get(section).is_some_and(Value::is_object) {
        root.insert(section.to_owned(), Value::Object(Map::new()));
    }
    if let Some(Value::Object(obj)) = root.get_mut(section) {
        obj.insert(key.to_owned(), json!(val));
    }
}

/// Seeds `Default/Preferences` with Chromium's password manager and form autofill disabled
/// (`W1`), preserving any unrelated user preferences, and removes any stale `DevToolsActivePort`
/// file left by older builds.
pub(super) fn seed_hardened_profile_preferences(profile_dir: &Path) -> Result<(), String> {
    let _ = std::fs::remove_file(profile_dir.join("DevToolsActivePort"));
    let default_dir = profile_dir.join("Default");
    create_profile_dir(&default_dir)?;
    let prefs_path = default_dir.join("Preferences");
    let mut root = std::fs::read_to_string(&prefs_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| match v {
            Value::Object(map) => Some(map),
            _ => None,
        })
        .unwrap_or_default();
    root.insert("credentials_enable_service".to_owned(), json!(false));
    root.insert("credentials_enable_autosignin".to_owned(), json!(false));
    set_nested_bool(&mut root, "profile", "password_manager_enabled", false);
    set_nested_bool(&mut root, "autofill", "profile_enabled", false);
    set_nested_bool(&mut root, "autofill", "credit_card_enabled", false);
    let encoded = serde_json::to_vec(&Value::Object(root))
        .map_err(|e| format!("Failed to encode Chromium profile preferences: {e}"))?;
    let tmp = default_dir.join(format!("Preferences.tmp-{}", Uuid::new_v4()));
    std::fs::write(&tmp, &encoded)
        .map_err(|e| format!("Failed to write Chromium profile preferences: {e}"))?;
    if std::fs::rename(&tmp, &prefs_path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(&prefs_path, &encoded)
            .map_err(|e| format!("Failed to update Chromium profile preferences: {e}"))?;
    }
    Ok(())
}

pub(super) fn prepare_ephemeral_profile() -> Result<PreparedProfile, String> {
    let dir = std::env::temp_dir().join(format!("sage-cdp-{}", Uuid::new_v4()));
    create_profile_dir(&dir)?;
    seed_hardened_profile_preferences(&dir)?;
    Ok(PreparedProfile {
        dir,
        ephemeral: true,
        lock: None,
    })
}

/// Acquires an exclusive lock on `preferred/.sage-browser-profile.lock` for persistent cookies,
/// seeds hardened password-manager/autofill-disabled preferences, or falls back to a clean
/// ephemeral temp profile (`ephemeral_fallback == true`) if locked by another Sage window.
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
        Ok(()) => {
            seed_hardened_profile_preferences(preferred)?;
            Ok((
                PreparedProfile {
                    dir: preferred.to_path_buf(),
                    ephemeral: false,
                    lock: Some(file),
                },
                false,
            ))
        }
        Err(TryLockError::WouldBlock) => Ok((prepare_ephemeral_profile()?, true)),
        Err(TryLockError::Error(e)) => {
            Err(format!("Failed to lock browser profile directory: {e}"))
        }
    }
}
