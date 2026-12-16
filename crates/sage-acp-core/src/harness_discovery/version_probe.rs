use std::{
    borrow::Cow,
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, OnceLock, mpsc},
    thread,
    time::{Duration, Instant},
};

use super::{ProbeLimits, VERSION_POLL_INTERVAL};

#[derive(Clone)]
pub struct StreamOutput {
    pub bytes: Vec<u8>,
    pub truncated: bool,
}

#[derive(Clone)]
pub struct VersionCommandOutput {
    pub stdout: StreamOutput,
    pub stderr: StreamOutput,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct VersionProbeCacheKey {
    canonical_path: PathBuf,
    byte_len: u64,
    sha256: String,
}

struct CachedVersionProbe {
    recorded_at: Instant,
    output: VersionCommandOutput,
}

const VERSION_PROBE_CACHE_TTL: Duration = Duration::from_secs(5);
const VERSION_PROBE_CACHE_MAX: usize = 32;

fn version_probe_cache() -> &'static Mutex<HashMap<VersionProbeCacheKey, CachedVersionProbe>> {
    static CACHE: OnceLock<Mutex<HashMap<VersionProbeCacheKey, CachedVersionProbe>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn version_probe_cache_key(path: &Path) -> Option<VersionProbeCacheKey> {
    let canonical_path = path.canonicalize().ok()?;
    let byte_len = std::fs::metadata(&canonical_path).ok()?.len();
    let sha256 = super::claude::cached_sha256_file(&canonical_path)?;
    Some(VersionProbeCacheKey {
        canonical_path,
        byte_len,
        sha256,
    })
}

pub(crate) fn run_version_command(
    path: &Path,
    extra_env: &[(&str, &str)],
    limits: ProbeLimits,
) -> Option<VersionCommandOutput> {
    let cache_key = version_probe_cache_key(path);
    if let Some(key) = &cache_key {
        let mut guard = version_probe_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = guard.get(key) {
            if entry.recorded_at.elapsed() <= VERSION_PROBE_CACHE_TTL {
                return Some(entry.output.clone());
            }
            guard.remove(key);
        }
    }
    let output = run_bounded_command_with_env(
        path,
        &[std::ffi::OsStr::new("--version")],
        None,
        extra_env,
        limits,
    )?;
    if let Some(key) = cache_key {
        let mut guard = version_probe_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|_, entry| entry.recorded_at.elapsed() <= VERSION_PROBE_CACHE_TTL);
        if guard.len() >= VERSION_PROBE_CACHE_MAX
            && !guard.contains_key(&key)
            && let Some(oldest) = guard.keys().next().cloned()
        {
            guard.remove(&oldest);
        }
        guard.insert(
            key,
            CachedVersionProbe {
                recorded_at: Instant::now(),
                output: output.clone(),
            },
        );
    }
    Some(output)
}

fn spawn_path(path: &Path) -> Cow<'_, Path> {
    #[cfg(windows)]
    {
        let is_batch = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"));
        if is_batch {
            let cleaned = super::validation::clean_display_path(path);
            return Cow::Owned(PathBuf::from(cleaned));
        }
    }
    Cow::Borrowed(path)
}

pub fn run_bounded_command(
    path: &Path,
    args: &[&std::ffi::OsStr],
    current_dir: Option<&Path>,
    limits: ProbeLimits,
) -> Option<VersionCommandOutput> {
    run_bounded_command_with_env(path, args, current_dir, &[], limits)
}

pub fn run_bounded_command_with_env(
    path: &Path,
    args: &[&std::ffi::OsStr],
    current_dir: Option<&Path>,
    extra_env: &[(&str, &str)],
    limits: ProbeLimits,
) -> Option<VersionCommandOutput> {
    let resolved = spawn_path(path);
    let mut command = Command::new(resolved.as_ref());
    if let Some(directory) = current_dir {
        command.current_dir(directory);
    }
    command
        .args(args)
        .envs(extra_env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(sage_process::console::CREATION_FLAGS);
    }
    let mut child = sage_process::spawn::spawn_std(&mut command).ok()?;
    let stdout = child.stdout.take()?;
    let stderr = child.stderr.take()?;
    let (stdout_tx, stdout_rx) = mpsc::sync_channel(1);
    let (stderr_tx, stderr_rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let _ = stdout_tx.send(read_stream_bounded(stdout, limits.output_bytes_max));
    });
    thread::spawn(move || {
        let _ = stderr_tx.send(read_stream_bounded(stderr, limits.output_bytes_max));
    });

    let deadline = Instant::now() + limits.command_deadline;
    let status = wait_for_exit_before(&mut child, deadline);
    let Some(status) = status else {
        let _ = child.kill();
        let reaped = reap_before(&mut child, Instant::now() + limits.reap_deadline);
        if !reaped {
            handoff_version_reaper(child, stdout_rx, stderr_rx);
        }
        return None;
    };
    if !status.success() {
        let _ = receive_stream_before(stdout_rx, deadline);
        let _ = receive_stream_before(stderr_rx, deadline);
        return None;
    }

    let stdout = receive_stream_before(stdout_rx, deadline)?;
    let stderr = receive_stream_before(stderr_rx, deadline)?;
    (!stdout.truncated && !stderr.truncated).then_some(VersionCommandOutput { stdout, stderr })
}

fn wait_for_exit_before(
    child: &mut std::process::Child,
    deadline: Instant,
) -> Option<std::process::ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(VERSION_POLL_INTERVAL),
            Ok(None) | Err(_) => return None,
        }
    }
}

fn read_stream_bounded(mut stream: impl Read, limit: usize) -> StreamOutput {
    let mut output = StreamOutput {
        bytes: Vec::with_capacity(limit.min(8 * 1024)),
        truncated: false,
    };
    let mut buffer = [0_u8; 8 * 1024];
    while let Ok(read) = stream.read(&mut buffer) {
        if read == 0 {
            break;
        }
        let remaining = limit.saturating_sub(output.bytes.len());
        let retained = remaining.min(read);
        output.bytes.extend_from_slice(&buffer[..retained]);
        output.truncated |= retained < read;
    }
    output
}

fn receive_stream_before(
    receiver: mpsc::Receiver<StreamOutput>,
    deadline: Instant,
) -> Option<StreamOutput> {
    receiver
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok()
}

fn reap_before(child: &mut std::process::Child, deadline: Instant) -> bool {
    wait_for_exit_before(child, deadline).is_some()
}

fn handoff_version_reaper(
    mut child: std::process::Child,
    stdout: mpsc::Receiver<StreamOutput>,
    stderr: mpsc::Receiver<StreamOutput>,
) {
    thread::spawn(move || {
        let _readers = (stdout, stderr);
        let _ = child.kill();
        let _ = child.wait();
    });
}
