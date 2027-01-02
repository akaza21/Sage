use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const REPLACE_RUNNING_ARG: &str = "--replace-running";
pub const INSTANCE_META_FILE: &str = "sage-instance.json";
const MAX_INSTANCE_META_BYTES: u64 = 4096;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunningInstanceInfo {
    pub pid: u32,
    pub exe_path: String,
    pub exe_len: u64,
    pub exe_modified_ms: u64,
    pub version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceConflictAction {
    ActivateExisting,
    ReplaceExisting,
}

/// Grace past `runtime::shutdown_limit()` for remote last work, language servers, and end-of-session teardown.
const SHUTDOWN_WATCHDOG_HEADROOM: Duration = Duration::from_secs(14);
const REPLACE_HANDOFF_MARGIN: Duration = Duration::from_secs(5);

pub fn shutdown_watchdog_limit() -> Duration {
    crate::runtime::shutdown_limit() + SHUTDOWN_WATCHDOG_HEADROOM
}

pub fn replace_handoff_limit() -> Duration {
    shutdown_watchdog_limit() + REPLACE_HANDOFF_MARGIN
}

pub fn has_replace_running_arg<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    args.into_iter()
        .any(|arg| arg.as_ref() == OsStr::new(REPLACE_RUNNING_ARG))
}

pub fn decide_instance_conflict(
    running: Option<&RunningInstanceInfo>,
    launching: Option<&RunningInstanceInfo>,
    replace_flag: bool,
) -> InstanceConflictAction {
    if replace_flag {
        return InstanceConflictAction::ReplaceExisting;
    }
    let (Some(running), Some(launching)) = (running, launching) else {
        return InstanceConflictAction::ActivateExisting;
    };
    let same_path = if cfg!(windows) {
        running.exe_path.eq_ignore_ascii_case(&launching.exe_path)
    } else {
        running.exe_path == launching.exe_path
    };
    if same_path
        && running.exe_len == launching.exe_len
        && running.exe_modified_ms == launching.exe_modified_ms
        && running.version == launching.version
    {
        InstanceConflictAction::ActivateExisting
    } else {
        InstanceConflictAction::ReplaceExisting
    }
}

pub fn current_instance_info() -> Option<RunningInstanceInfo> {
    let exe = std::env::current_exe().ok()?;
    let canonical = fs::canonicalize(&exe).unwrap_or(exe);
    let meta = fs::metadata(&canonical).ok()?;
    let exe_modified_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    Some(RunningInstanceInfo {
        pid: std::process::id(),
        exe_path: canonical.to_string_lossy().into_owned(),
        exe_len: meta.len(),
        exe_modified_ms,
        version: env!("CARGO_PKG_VERSION").to_owned(),
    })
}

pub(super) fn write_running_instance(
    profile_dir: &Path,
    info: &RunningInstanceInfo,
) -> Option<PathBuf> {
    let meta_path = profile_dir.join(INSTANCE_META_FILE);
    if fs::symlink_metadata(&meta_path).is_ok_and(|m| m.file_type().is_symlink()) {
        return None;
    }
    let bytes = serde_json::to_vec(info).ok()?;
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = profile_dir.join(format!(".sage-instance.{}.{seq}.tmp", std::process::id()));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = opts.open(&tmp_path).ok()?;
    if file.write_all(&bytes).is_err() {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return None;
    }
    drop(file);
    if fs::rename(&tmp_path, &meta_path).is_err() {
        let _ = fs::remove_file(&tmp_path);
        return None;
    }
    Some(meta_path)
}

fn read_instance_file(meta_path: &Path) -> Option<RunningInstanceInfo> {
    let meta = fs::symlink_metadata(meta_path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let file = opts.open(meta_path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    file.take(MAX_INSTANCE_META_BYTES + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > MAX_INSTANCE_META_BYTES {
        return None;
    }
    serde_json::from_slice(&buf).ok()
}

#[cfg(unix)]
fn unix_pid_is_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    if pid <= 1 {
        return false;
    }
    // SAFETY: `pid > 1` is a positive PID and signal `0` probes liveness without signaling.
    let rc = unsafe { libc::kill(pid, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

pub(super) fn read_running_instance(profile_dir: &Path) -> Option<RunningInstanceInfo> {
    let info = read_instance_file(&profile_dir.join(INSTANCE_META_FILE))?;
    #[cfg(unix)]
    if !unix_pid_is_alive(info.pid) {
        return None;
    }
    Some(info)
}

pub(super) fn clear_running_instance_if_owned(meta_path: &Path) {
    if read_instance_file(meta_path).is_some_and(|info| info.pid == std::process::id()) {
        let _ = fs::remove_file(meta_path);
    }
}

pub fn clear_running_instance_for_profile(profile_dir: &Path) {
    clear_running_instance_if_owned(&profile_dir.join(INSTANCE_META_FILE));
}

#[cfg(unix)]
pub(crate) fn unix_control_socket_path(profile_dir: &Path) -> Option<PathBuf> {
    let path = profile_dir.join("sage-instance.sock");
    path.to_str().is_some_and(|s| s.len() <= 96).then_some(path)
}
