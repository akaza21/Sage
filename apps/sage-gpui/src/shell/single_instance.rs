//! Per-profile single-instance mutex and existing-window activation so reopening
//! `sage-gpui.exe` focuses the live (or tray-hidden) Sage window instead of spawning
//! a duplicate desktop instance.

use std::ffi::OsStr;
use std::path::Path;

/// Environment opt-out for automated multi-instance test runs.
pub const ALLOW_MULTI_INSTANCE_ENV: &str = "SAGE_ALLOW_MULTI_INSTANCE";

/// Hidden top-level Win32 class shared between `single_instance` and `tray`.
#[cfg(windows)]
pub(crate) const TRAY_WINDOW_CLASS: &str = "SageGpuiTrayHostClass";

/// Custom Win32 message (`WM_APP + 2`) sent by a second instance to restore & focus the live window.
#[cfg(windows)]
pub(crate) const WM_SAGE_ACTIVATE: u32 = 0x8000 + 2;

const HELPER_MODE_ARGS: &[&str] = &[
    "--voice-worker",
    "--artifacts-mcp-bridge",
    "--agents-mcp-bridge",
    "--sage-browser-mcp-stdio",
];

/// Returns `true` when the process is running as a stdio/MCP/voice helper or when
/// `SAGE_ALLOW_MULTI_INSTANCE` explicitly permits multiple GUI instances.
pub fn should_bypass_single_instance<I, S>(args: I, allow_multi_env: Option<&str>) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    allow_multi_env.is_some_and(|raw| {
        ["1", "true", "yes"]
            .iter()
            .any(|yes| raw.trim().eq_ignore_ascii_case(yes))
    }) || args.into_iter().any(|arg| {
        arg.as_ref()
            .to_str()
            .is_some_and(|s| HELPER_MODE_ARGS.contains(&s))
    })
}

/// Deterministic 64-bit FNV-1a hex fingerprint of a profile directory path.
pub fn profile_instance_hash(profile_dir: &Path) -> String {
    let raw = profile_dir.to_string_lossy();
    let normalized = if cfg!(windows) {
        raw.replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    } else {
        raw.trim_end_matches('/').to_owned()
    };
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in normalized.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[cfg(windows)]
pub(crate) fn tray_window_title(profile_dir: &Path) -> String {
    format!("SageGpuiTrayHost-{}", profile_instance_hash(profile_dir))
}

#[cfg(windows)]
fn instance_mutex_name(profile_dir: &Path) -> String {
    format!(
        "Local\\SageGpuiSingleInstance-{}",
        profile_instance_hash(profile_dir)
    )
}

/// Keeps the per-profile OS single-instance lock alive until the process exits.
/// Holds the shared `sage-instance.lock` file lock on every platform so the desktop
/// app and `sage-host` daemon never open the same profile databases concurrently.
pub struct SingleInstanceGuard {
    #[cfg(windows)]
    handle: Option<isize>,
    lock_file: Option<std::fs::File>,
}

impl SingleInstanceGuard {
    fn noop() -> Self {
        Self {
            #[cfg(windows)]
            handle: None,
            lock_file: None,
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if let Some(file) = self.lock_file.take() {
            let _ = file.unlock();
        }
        #[cfg(windows)]
        if let Some(raw) = self.handle.take() {
            use windows::Win32::Foundation::{CloseHandle, HANDLE};
            // SAFETY: `raw` was returned by `CreateMutexW` and is closed at most once on Drop.
            unsafe {
                let _ = CloseHandle(HANDLE(raw as _));
            }
        }
    }
}

/// Result of attempting to become the active GUI instance for a profile directory.
pub enum SingleInstanceStatus {
    Acquired(SingleInstanceGuard),
    ActivatedExisting,
    StillClosing,
}

/// Acquires the per-profile single-instance lock, or signals the running instance to
/// restore & focus its window if one is already active for `profile_dir`. On Windows it waits
/// for an instance that is closing, until `shutdown_limit`.
pub fn try_acquire_or_activate(profile_dir: &Path) -> SingleInstanceStatus {
    let env_val = std::env::var(ALLOW_MULTI_INSTANCE_ENV).ok();
    if should_bypass_single_instance(std::env::args_os().skip(1), env_val.as_deref()) {
        return SingleInstanceStatus::Acquired(SingleInstanceGuard::noop());
    }
    try_acquire_profile_lock(profile_dir)
}

/// Acquires the OS single-instance lock for `profile_dir` without checking CLI/env bypass flags.
pub fn try_acquire_profile_lock(profile_dir: &Path) -> SingleInstanceStatus {
    #[cfg(windows)]
    {
        acquire_or_activate_windows(profile_dir)
    }
    #[cfg(not(windows))]
    {
        acquire_lockfile_unix(profile_dir)
    }
}

#[cfg(not(windows))]
fn acquire_lockfile_unix(profile_dir: &Path) -> SingleInstanceStatus {
    use std::fs::TryLockError;
    use std::io::Write as _;

    let locked = open_lock_file(profile_dir).and_then(|file| match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(_)) => Err("single-instance lock unavailable on this filesystem"),
    });
    let (status, message) = match locked {
        Ok(Some(file)) => {
            return SingleInstanceStatus::Acquired(SingleInstanceGuard {
                lock_file: Some(file),
            });
        }
        Ok(None) => (
            SingleInstanceStatus::ActivatedExisting,
            "Sage is already running for this profile.\n".to_owned(),
        ),
        Err(reason) => (
            SingleInstanceStatus::Acquired(SingleInstanceGuard::noop()),
            format!("Sage warning: {reason}; continuing without lock.\n"),
        ),
    };
    let _ = std::io::stderr().write_all(message.as_bytes());
    status
}

#[cfg(not(windows))]
fn open_lock_file(profile_dir: &Path) -> Result<std::fs::File, &'static str> {
    use std::fs::{self, DirBuilder, OpenOptions, Permissions};
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};

    (DirBuilder::new().recursive(true).mode(0o700))
        .create(profile_dir)
        .map_err(|_| "could not prepare profile directory for single-instance lock")?;
    let lock_path = profile_dir.join("sage-instance.lock");
    if fs::symlink_metadata(&lock_path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err("refusing symlinked single-instance lockfile");
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&lock_path)
        .map_err(|_| "could not open single-instance lockfile")?;
    if !file.metadata().is_ok_and(|meta| meta.is_file()) {
        return Err("single-instance lock path is not a regular file");
    }
    let _ = file.set_permissions(Permissions::from_mode(0o600));
    Ok(file)
}

#[cfg(windows)]
fn open_lock_file_windows(profile_dir: &Path) -> Result<std::fs::File, &'static str> {
    use std::fs::{self, OpenOptions};

    fs::create_dir_all(profile_dir)
        .map_err(|_| "could not prepare profile directory for single-instance lock")?;
    let lock_path = profile_dir.join("sage-instance.lock");
    if fs::symlink_metadata(&lock_path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err("refusing symlinked single-instance lockfile");
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|_| "could not open single-instance lockfile")?;
    if !file.metadata().is_ok_and(|meta| meta.is_file()) {
        return Err("single-instance lock path is not a regular file");
    }
    Ok(file)
}

#[cfg(windows)]
fn acquire_or_activate_windows(profile_dir: &Path) -> SingleInstanceStatus {
    use std::fs::TryLockError;
    use std::io::Write as _;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, LPARAM, WPARAM,
    };
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{
        ASFW_ANY, AllowSetForegroundWindow, FindWindowW, PostMessageW,
    };
    use windows::core::PCWSTR;

    let mutex_wide = to_wide_null(&instance_mutex_name(profile_dir));
    let class_wide = to_wide_null(TRAY_WINDOW_CLASS);
    let title_wide = to_wide_null(&tray_window_title(profile_dir));
    let deadline = Instant::now() + crate::runtime::shutdown_limit();
    while Instant::now() < deadline {
        // SAFETY: `mutex_wide` is NUL-terminated UTF-16 and lives across the Win32 call.
        let created = unsafe { CreateMutexW(None, false, PCWSTR(mutex_wide.as_ptr())) };
        let Ok(handle) = created else {
            return SingleInstanceStatus::Acquired(SingleInstanceGuard::noop());
        };
        // SAFETY: `GetLastError` reads the calling thread's error slot set by `CreateMutexW`.
        if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
            match open_lock_file_windows(profile_dir) {
                Ok(file) => match file.try_lock() {
                    Ok(()) => {
                        return SingleInstanceStatus::Acquired(SingleInstanceGuard {
                            handle: Some(handle.0 as isize),
                            lock_file: Some(file),
                        });
                    }
                    Err(TryLockError::WouldBlock) => {
                        // SAFETY: release mutex while waiting for daemon holding `sage-instance.lock`.
                        unsafe {
                            let _ = CloseHandle(handle);
                        }
                        let _ = std::io::stderr().write_all(
                            b"Sage daemon (sage-host) is currently using this profile.\n",
                        );
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                    Err(TryLockError::Error(_)) => {
                        return SingleInstanceStatus::Acquired(SingleInstanceGuard {
                            handle: Some(handle.0 as isize),
                            lock_file: None,
                        });
                    }
                },
                Err(_) => {
                    return SingleInstanceStatus::Acquired(SingleInstanceGuard {
                        handle: Some(handle.0 as isize),
                        lock_file: None,
                    });
                }
            }
        }
        // SAFETY: `handle` is open and closed once; both buffers are NUL-terminated UTF-16.
        let found = unsafe {
            let _ = CloseHandle(handle);
            FindWindowW(PCWSTR(class_wide.as_ptr()), PCWSTR(title_wide.as_ptr()))
        };
        if let Ok(hwnd) = found
            && !hwnd.is_invalid()
        {
            // SAFETY: `hwnd` is the existing instance's hidden tray/control window.
            unsafe {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let _ = PostMessageW(Some(hwnd), WM_SAGE_ACTIVATE, WPARAM(0), LPARAM(0));
            }
            return SingleInstanceStatus::ActivatedExisting;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    SingleInstanceStatus::StillClosing
}

#[cfg(windows)]
pub(crate) fn to_wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}
