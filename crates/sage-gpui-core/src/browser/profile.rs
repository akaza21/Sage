//! Persistent & ephemeral Chromium `--user-data-dir` profile locking and stale cleanup (`BP-0`).

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{App, AppContext as _, Entity};
use sage_core::profile_dir::profile_dir_from_env;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::state::WorkbenchState;

pub const PROFILE_LOCK_FALLBACK_TOAST: &str =
    "Another Sage window is using the browser profile; this window's tabs won't stay signed in.";
const LEGACY_PROFILE_RESET_TOAST: &str = "Browser sign-ins were reset for improved security.";

fn has_sage_legacy_profile_marker(legacy: &Path) -> bool {
    if legacy.join(PROFILE_LOCK_FILENAME).is_file() {
        return true;
    }
    let prefs = legacy.join("Default").join("Preferences");
    std::fs::read_to_string(prefs).ok().is_some_and(|raw| {
        raw.contains("\"password_manager_enabled\"")
            || raw.contains("\"credentials_enable_service\"")
    })
}

/// Safely removes a pre-Wave-37 legacy `<parent>/browser-profile` directory ONLY for the default
/// OS app-data profile (`BB9`), verifying a Sage marker, refusing symlinks/junctions, and taking
/// the profile lock first so an older running build cannot lose its live profile.
fn cleanup_legacy_sibling_browser_profile(profile_dir: &Path) -> bool {
    let expected = matches!(profile_dir_from_env(), Ok(None))
        .then(crate::runtime::default_os_sage_profile_dir)
        .flatten();
    cleanup_legacy_sibling_browser_profile_checked(profile_dir, expected.as_deref())
}

pub fn remove_legacy_profile(state: &Entity<WorkbenchState>, cx: &App) {
    let profile_dir = state.read(cx).runtime.profile_dir().to_path_buf();
    let state = state.downgrade();
    cx.spawn(async move |cx| {
        let removed = cx
            .background_spawn(async move { cleanup_legacy_sibling_browser_profile(&profile_dir) })
            .await;
        if removed {
            let _ = state.update(cx, |state, cx| {
                state.push_toast(LEGACY_PROFILE_RESET_TOAST, false);
                cx.notify();
            });
        }
    })
    .detach();
}

pub fn cleanup_legacy_sibling_browser_profile_checked(
    profile_dir: &Path,
    expected_default_profile: Option<&Path>,
) -> bool {
    let Some(expected) = expected_default_profile else {
        return false;
    };
    if profile_dir != expected
        || profile_dir.file_name().and_then(|n| n.to_str()) != Some("profile")
    {
        return false;
    }
    let Some(parent) = profile_dir.parent() else {
        return false;
    };
    let legacy = parent.join("browser-profile");
    let Ok(meta) = std::fs::symlink_metadata(&legacy) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() || !has_sage_legacy_profile_marker(&legacy) {
        return false;
    }
    let lock_path = legacy.join(PROFILE_LOCK_FILENAME);
    let Ok(lock_file) = open_profile_lock_file(&lock_path) else {
        return false;
    };
    if lock_file.try_lock().is_err() {
        return false;
    }
    // P3-10: keep the exclusive lock held while removing every other entry inside `legacy` so
    // an older build cannot acquire the lock mid-cleanup, then drop and remove the empty dir.
    if let Ok(entries) = std::fs::read_dir(&legacy) {
        for entry in entries.flatten().take(MAX_STALE_SWEEP_ENTRIES) {
            let path = entry.path();
            if path == lock_path {
                continue;
            }
            let _ = if path.is_dir() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
        }
    }
    drop(lock_file);
    let _ = std::fs::remove_file(&lock_path);
    remove_profile_dir_retry(&legacy);
    !legacy.exists()
}

pub(super) const PROFILE_LOCK_FILENAME: &str = ".sage-browser-profile.lock";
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

pub(super) fn create_private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(path)
}

fn create_profile_dir(path: &Path) -> Result<(), String> {
    create_private_dir(path).map_err(|e| format!("Failed to create browser profile: {e}"))
}

fn set_nested_bool(root: &mut Map<String, Value>, section: &str, key: &str, val: bool) {
    let section = root.entry(section).or_insert_with(|| json!({}));
    if !section.is_object() {
        *section = json!({});
    }
    section[key] = json!(val);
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
        .and_then(|raw| serde_json::from_str::<Map<String, Value>>(&raw).ok())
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

fn open_profile_lock_file(lock_path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(lock_path)
}

/// Returns the Chromium `--user-data-dir` for `host_instance_id` (`None` = local browser
/// profile, `Some(id)` = isolated `<profile_dir>/browser-profiles/<id>`).
pub fn host_browser_profile_dir(
    profile_dir: &Path,
    host_instance_id: Option<&str>,
) -> sage_core::error::AppResult<PathBuf> {
    let Some(host_id) = host_instance_id else {
        return Ok(profile_dir.join("browser-profile"));
    };
    let valid = !host_id.is_empty()
        && host_id.len() <= 128
        && host_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !valid {
        return Err(sage_core::error::AppError::InvalidRequest(
            "Invalid remote host profile identifier".into(),
        ));
    }
    Ok(profile_dir.join("browser-profiles").join(host_id))
}

/// Acquires an exclusive per-host `.sage-browser-profile.lock` under
/// `<profile_dir>/browser-profiles/<host_instance_id>` (or local `browser-profile` when `None`).
pub fn prepare_host_browser_profile(
    profile_dir: &Path,
    host_instance_id: Option<&str>,
) -> sage_core::error::AppResult<(PreparedProfile, bool)> {
    let dir = host_browser_profile_dir(profile_dir, host_instance_id)?;
    prepare_browser_profile(&dir)
}

/// Acquires an exclusive lock on `preferred/.sage-browser-profile.lock` for persistent cookies,
/// seeds hardened password-manager/autofill-disabled preferences, or falls back to a clean
/// ephemeral temp profile (`ephemeral_fallback == true`) if locked by another Sage window.
pub fn prepare_browser_profile(
    preferred: &Path,
) -> sage_core::error::AppResult<(PreparedProfile, bool)> {
    use sage_core::error::AppError;
    create_profile_dir(preferred).map_err(AppError::InvalidRequest)?;
    let lock_path = preferred.join(PROFILE_LOCK_FILENAME);
    let file = open_profile_lock_file(&lock_path).map_err(|e| {
        AppError::InvalidRequest(format!("Failed to open browser profile lock: {e}"))
    })?;
    match file.try_lock() {
        Ok(()) => {
            seed_hardened_profile_preferences(preferred).map_err(AppError::InvalidRequest)?;
            Ok((
                PreparedProfile {
                    dir: preferred.to_path_buf(),
                    ephemeral: false,
                    lock: Some(file),
                },
                false,
            ))
        }
        Err(TryLockError::WouldBlock) => Ok((
            prepare_ephemeral_profile().map_err(AppError::InvalidRequest)?,
            true,
        )),
        Err(TryLockError::Error(e)) => Err(AppError::InvalidRequest(format!(
            "Failed to lock browser profile directory: {e}"
        ))),
    }
}
