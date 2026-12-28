use sage_core::sync::lock;
use std::{
    borrow::Cow,
    collections::HashMap,
    io::Read,
    path::Path,
    process::{Command, Stdio},
    sync::{LazyLock, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use super::{ProbeLimits, binary_cache::BinaryFileIdentity, binary_cache::read_binary_identity};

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

type ProgramIdentity = (BinaryFileIdentity, String);

const VERSION_PROBE_CACHE_TTL: Duration = Duration::from_secs(5);
const VERSION_PROBE_CACHE_MAX: usize = 32;

static RECENT_PROBES: LazyLock<Mutex<HashMap<ProgramIdentity, (Instant, VersionCommandOutput)>>> =
    LazyLock::new(Mutex::default);

fn program_identity(path: &Path) -> Option<ProgramIdentity> {
    let started = read_binary_identity(path)?;
    let sha256 = super::claude::cached_sha256_file(path)?;
    Some((started, sha256))
}

pub(crate) fn run_version_command(
    path: &Path,
    extra_env: &[(&str, &str)],
    limits: ProbeLimits,
) -> Option<VersionCommandOutput> {
    let program = program_identity(path);
    if let Some(program) = &program {
        let mut recent = lock(&RECENT_PROBES);
        recent.retain(|_, (at, _)| at.elapsed() <= VERSION_PROBE_CACHE_TTL);
        if let Some((_, output)) = recent.get(program) {
            return Some(output.clone());
        }
    }
    let output = run_bounded_command_with_env(
        path,
        &[std::ffi::OsStr::new("--version")],
        None,
        extra_env,
        limits,
    )?;
    if let Some(program) = program {
        let mut recent = lock(&RECENT_PROBES);
        recent.retain(|_, (at, _)| at.elapsed() <= VERSION_PROBE_CACHE_TTL);
        if recent.len() >= VERSION_PROBE_CACHE_MAX
            && !recent.contains_key(&program)
            && let Some(other) = recent.keys().next().cloned()
        {
            recent.remove(&other);
        }
        recent.insert(program, (Instant::now(), output.clone()));
    }
    Some(output)
}

fn spawn_path(path: &Path) -> Cow<'_, Path> {
    let is_batch = path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
    });
    if cfg!(windows) && is_batch {
        return Cow::Owned(super::validation::clean_display_path(path).into());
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
    let mut child = sage_process::spawn::spawn_std(&mut command).ok()?;
    let stdout = read_on_thread(child.stdout.take()?, limits.output_bytes_max);
    let stderr = read_on_thread(child.stderr.take()?, limits.output_bytes_max);

    let deadline = Instant::now() + limits.command_deadline;
    let Some(status) = wait_for_exit_before(&mut child, deadline) else {
        let _ = child.kill();
        if wait_for_exit_before(&mut child, Instant::now() + limits.reap_deadline).is_none() {
            thread::spawn(move || {
                let _readers = (stdout, stderr);
                let _ = child.kill();
                let _ = child.wait();
            });
        }
        return None;
    };
    let receive = |stream: mpsc::Receiver<StreamOutput>| {
        let left = deadline.saturating_duration_since(Instant::now());
        stream.recv_timeout(left).ok()
    };
    let (stdout, stderr) = (receive(stdout), receive(stderr));
    let output = VersionCommandOutput {
        stdout: stdout?,
        stderr: stderr?,
    };
    (status.success() && !output.stdout.truncated && !output.stderr.truncated).then_some(output)
}

fn wait_for_exit_before(
    child: &mut std::process::Child,
    deadline: Instant,
) -> Option<std::process::ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
            Ok(None) | Err(_) => return None,
        }
    }
}

fn read_on_thread(
    stream: impl Read + Send + 'static,
    limit: usize,
) -> mpsc::Receiver<StreamOutput> {
    let (sender, receiver) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let _ = sender.send(read_stream_bounded(stream, limit));
    });
    receiver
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
