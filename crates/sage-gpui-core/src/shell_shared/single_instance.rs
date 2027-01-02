//! Per-profile single-instance lock, binary-identity handoff, and existing-window activation.

#[path = "single_instance/meta.rs"]
mod meta;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

#[cfg(unix)]
pub(crate) use self::meta::unix_control_socket_path;
pub use self::meta::{
    INSTANCE_META_FILE, InstanceConflictAction, REPLACE_RUNNING_ARG, RunningInstanceInfo,
    clear_running_instance_for_profile, current_instance_info, decide_instance_conflict,
    has_replace_running_arg, replace_handoff_limit, shutdown_watchdog_limit,
};

pub const ALLOW_MULTI_INSTANCE_ENV: &str = "SAGE_ALLOW_MULTI_INSTANCE";

#[cfg(windows)]
pub(crate) const TRAY_WINDOW_CLASS: &str = "SageGpuiTrayHostClass";

#[cfg(windows)]
pub(crate) const WM_SAGE_ACTIVATE: u32 = 0x8000 + 2;

#[cfg(windows)]
pub(crate) const WM_SAGE_REPLACE: u32 = 0x8000 + 6;

const HELPER_MODE_ARGS: &[&str] = &[
    "--voice-worker",
    "--artifacts-mcp-bridge",
    "--agents-mcp-bridge",
    "--sage-browser-mcp-stdio",
];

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

pub struct SingleInstanceGuard {
    #[cfg(windows)]
    handle: Option<isize>,
    lock_file: Option<std::fs::File>,
    meta_path: Option<PathBuf>,
}

impl SingleInstanceGuard {
    pub fn owns_lock(&self) -> bool {
        self.lock_file.is_some()
    }

    fn noop() -> Self {
        Self {
            #[cfg(windows)]
            handle: None,
            lock_file: None,
            meta_path: None,
        }
    }

    fn with_meta(
        mut self,
        profile_dir: &Path,
        launching: Option<&RunningInstanceInfo>,
    ) -> SingleInstanceStatus {
        self.meta_path = launching.and_then(|info| meta::write_running_instance(profile_dir, info));
        SingleInstanceStatus::Acquired(self)
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if let Some(meta_path) = self.meta_path.take() {
            meta::clear_running_instance_if_owned(&meta_path);
        }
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

pub enum SingleInstanceStatus {
    Acquired(SingleInstanceGuard),
    ActivatedExisting,
    StillClosing,
}

pub fn try_acquire_or_activate(profile_dir: &Path) -> SingleInstanceStatus {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let env_val = std::env::var(ALLOW_MULTI_INSTANCE_ENV).ok();
    if should_bypass_single_instance(&args, env_val.as_deref()) {
        return SingleInstanceStatus::Acquired(SingleInstanceGuard::noop());
    }
    let replace_flag = has_replace_running_arg(&args);
    try_acquire_profile_lock_with_handoff(profile_dir, current_instance_info(), replace_flag)
}

pub fn try_acquire_profile_lock(profile_dir: &Path) -> SingleInstanceStatus {
    try_acquire_profile_lock_with_handoff(profile_dir, current_instance_info(), false)
}

pub fn try_acquire_profile_lock_with_handoff(
    profile_dir: &Path,
    launching: Option<RunningInstanceInfo>,
    replace_flag: bool,
) -> SingleInstanceStatus {
    #[cfg(windows)]
    {
        acquire_or_activate_windows(profile_dir, launching.as_ref(), replace_flag)
    }
    #[cfg(unix)]
    {
        acquire_lockfile_unix(profile_dir, launching.as_ref(), replace_flag)
    }
}

#[cfg(unix)]
fn send_unix_control(profile_dir: &Path, command: &[u8]) -> bool {
    use std::io::Write as _;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let Some(sock_path) = meta::unix_control_socket_path(profile_dir) else {
        return false;
    };
    if std::fs::symlink_metadata(&sock_path).is_ok_and(|m| m.file_type().is_symlink()) {
        return false;
    }
    let Ok(mut stream) = UnixStream::connect(&sock_path) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
    stream.write_all(command).is_ok()
}

#[cfg(unix)]
fn acquire_lockfile_unix(
    profile_dir: &Path,
    launching: Option<&RunningInstanceInfo>,
    replace_flag: bool,
) -> SingleInstanceStatus {
    use std::fs::TryLockError;
    use std::io::Write as _;
    use std::time::{Duration, Instant};

    let file = match open_lock_file(profile_dir) {
        Ok(file) => file,
        Err(reason) => {
            let msg = format!("Sage warning: {reason}; continuing without lock.\n");
            let _ = std::io::stderr().write_all(msg.as_bytes());
            return SingleInstanceStatus::Acquired(SingleInstanceGuard::noop());
        }
    };
    match file.try_lock() {
        Ok(()) => {
            return SingleInstanceGuard {
                lock_file: Some(file),
                meta_path: None,
            }
            .with_meta(profile_dir, launching);
        }
        Err(TryLockError::WouldBlock) => {}
        Err(TryLockError::Error(_)) => {
            let _ = std::io::stderr().write_all(
                b"Sage warning: single-instance lock unavailable on this filesystem; continuing without lock.\n",
            );
            return SingleInstanceStatus::Acquired(SingleInstanceGuard::noop());
        }
    }

    let running = meta::read_running_instance(profile_dir);
    match decide_instance_conflict(running.as_ref(), launching, replace_flag) {
        InstanceConflictAction::ActivateExisting => {
            let _ = send_unix_control(profile_dir, b"activate\n");
            let _ = std::io::stderr().write_all(b"Sage is already running for this profile.\n");
            SingleInstanceStatus::ActivatedExisting
        }
        InstanceConflictAction::ReplaceExisting => {
            let started = Instant::now();
            let signal_deadline = started + Duration::from_secs(2);
            let mut wait_deadline = started + replace_handoff_limit();
            let mut sent = false;
            while Instant::now() < wait_deadline {
                if !sent {
                    if send_unix_control(profile_dir, b"replace\n") {
                        sent = true;
                        wait_deadline = Instant::now() + replace_handoff_limit();
                    } else if running.is_some()
                        && meta::read_running_instance(profile_dir).is_none()
                    {
                        sent = true;
                    } else if Instant::now() >= signal_deadline {
                        let _ = std::io::stderr().write_all(
                            b"Could not signal the running Sage instance to replace it; quit Sage and try again.\n",
                        );
                        return SingleInstanceStatus::ActivatedExisting;
                    }
                }
                std::thread::sleep(Duration::from_millis(50));
                if file.try_lock().is_ok() {
                    return SingleInstanceGuard {
                        lock_file: Some(file),
                        meta_path: None,
                    }
                    .with_meta(profile_dir, launching);
                }
            }
            let _ = std::io::stderr().write_all(
                b"Timed out waiting for the running Sage instance to exit; quit Sage and try again.\n",
            );
            SingleInstanceStatus::ActivatedExisting
        }
    }
}

fn open_lock_file(profile_dir: &Path) -> Result<std::fs::File, &'static str> {
    use std::fs::{self, OpenOptions};

    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(profile_dir)
            .map_err(|_| "could not prepare profile directory for single-instance lock")?;
    }
    #[cfg(not(unix))]
    fs::create_dir_all(profile_dir)
        .map_err(|_| "could not prepare profile directory for single-instance lock")?;

    let lock_path = profile_dir.join("sage-instance.lock");
    if fs::symlink_metadata(&lock_path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err("refusing symlinked single-instance lockfile");
    }
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = opts
        .open(&lock_path)
        .map_err(|_| "could not open single-instance lockfile")?;
    if !file.metadata().is_ok_and(|meta| meta.is_file()) {
        return Err("single-instance lock path is not a regular file");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
    }
    Ok(file)
}

#[cfg(windows)]
fn post_tray_message(hwnd: windows::Win32::Foundation::HWND, message: u32) {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        ASFW_ANY, AllowSetForegroundWindow, PostMessageW,
    };
    // SAFETY: `hwnd` is the existing instance's hidden tray/control window.
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let _ = PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0));
    }
}

#[cfg(windows)]
fn acquire_or_activate_windows(
    profile_dir: &Path,
    launching: Option<&RunningInstanceInfo>,
    replace_flag: bool,
) -> SingleInstanceStatus {
    use std::fs::TryLockError;
    use std::io::Write as _;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
    use windows::core::PCWSTR;

    let mutex_wide = to_wide_null(&instance_mutex_name(profile_dir));
    let class_wide = to_wide_null(TRAY_WINDOW_CLASS);
    let title_wide = to_wide_null(&tray_window_title(profile_dir));
    let mut deadline = Instant::now() + replace_handoff_limit();
    let mut replace_sent = false;
    while Instant::now() < deadline {
        // SAFETY: `mutex_wide` is NUL-terminated UTF-16 and lives across the Win32 call.
        let created = unsafe { CreateMutexW(None, false, PCWSTR(mutex_wide.as_ptr())) };
        let Ok(handle) = created else {
            return SingleInstanceStatus::Acquired(SingleInstanceGuard::noop());
        };
        // SAFETY: `GetLastError` reads the calling thread's error slot set by `CreateMutexW`.
        if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
            match open_lock_file(profile_dir) {
                Ok(file) => match file.try_lock() {
                    Ok(()) => {
                        return SingleInstanceGuard {
                            handle: Some(handle.0 as isize),
                            lock_file: Some(file),
                            meta_path: None,
                        }
                        .with_meta(profile_dir, launching);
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
                        return SingleInstanceGuard {
                            handle: Some(handle.0 as isize),
                            lock_file: None,
                            meta_path: None,
                        }
                        .with_meta(profile_dir, launching);
                    }
                },
                Err(_) => {
                    return SingleInstanceStatus::Acquired(SingleInstanceGuard {
                        handle: Some(handle.0 as isize),
                        lock_file: None,
                        meta_path: None,
                    });
                }
            }
        }
        // SAFETY: `handle` is open and closed once.
        unsafe {
            let _ = CloseHandle(handle);
        }
        if !replace_sent {
            // SAFETY: both buffers are NUL-terminated UTF-16.
            let found =
                unsafe { FindWindowW(PCWSTR(class_wide.as_ptr()), PCWSTR(title_wide.as_ptr())) };
            if let Ok(hwnd) = found
                && !hwnd.is_invalid()
            {
                let running = meta::read_running_instance(profile_dir);
                match decide_instance_conflict(running.as_ref(), launching, replace_flag) {
                    InstanceConflictAction::ActivateExisting => {
                        post_tray_message(hwnd, WM_SAGE_ACTIVATE);
                        return SingleInstanceStatus::ActivatedExisting;
                    }
                    InstanceConflictAction::ReplaceExisting => {
                        post_tray_message(hwnd, WM_SAGE_REPLACE);
                        replace_sent = true;
                        deadline = Instant::now() + replace_handoff_limit();
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if replace_sent {
        // SAFETY: both buffers are NUL-terminated UTF-16.
        let found =
            unsafe { FindWindowW(PCWSTR(class_wide.as_ptr()), PCWSTR(title_wide.as_ptr())) };
        if found.is_ok_and(|hwnd| !hwnd.is_invalid()) {
            return SingleInstanceStatus::ActivatedExisting;
        }
    }
    SingleInstanceStatus::StillClosing
}

#[cfg(windows)]
pub(crate) fn to_wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}
