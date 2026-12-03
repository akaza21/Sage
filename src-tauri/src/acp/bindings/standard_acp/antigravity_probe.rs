//! Bounded pre-session CLI metadata probes for Antigravity (`agy models`) and
//! short-lived contained Standard ACP `initialize` / `authenticate` handshakes.
//! Registered in `reviewedSpawnModules` in `scripts/check-policy.mjs`.

use std::{
    ffi::OsString,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use sage_acp_protocol::usage::UsageSnapshot;
use sage_domain::harness::ModelOption;
#[cfg(unix)]
use sage_process::process_group::ProcessGroup;
#[cfg(windows)]
use sage_process::process_tree::ProcessTree;

use super::{
    AdmittedStandardAcpBinding,
    antigravity_models::parse_models_output,
    antigravity_usage::{parse_credits_output, parse_usage_output},
    environment::{extend_passthrough, launch_environment},
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const PROBE_REAP_TIMEOUT: Duration = Duration::from_millis(250);
const PROBE_POLL_INTERVAL: Duration = Duration::from_millis(5);
const PROBE_OUTPUT_BYTES_MAX: usize = 64 * 1024;
const MAX_CACHED_BINDINGS: usize = 8;
const RETRY_AFTER: Duration = Duration::from_secs(10);
const USAGE_CACHE_TTL: Duration = Duration::from_secs(60);

enum Probed {
    Models(Vec<ModelOption>),
    Failed(Instant, bool),
}

enum ProbedUsage {
    Usage(UsageSnapshot, Instant),
    Failed(Instant),
}

static PROBED: Mutex<Vec<([u8; 32], Probed)>> = Mutex::new(Vec::new());
static PROBING: Mutex<()> = Mutex::new(());
static PROBED_USAGE: Mutex<Vec<([u8; 32], ProbedUsage)>> = Mutex::new(Vec::new());
static PROBING_USAGE: Mutex<()> = Mutex::new(());

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn cache_entry(digest: [u8; 32], entry: Probed) {
    let mut cache = lock(&PROBED);
    if let Some((_, existing)) = cache.iter_mut().find(|(key, _)| *key == digest) {
        *existing = entry;
        return;
    }
    if cache.len() >= MAX_CACHED_BINDINGS {
        cache.remove(0);
    }
    cache.push((digest, entry));
}

pub(crate) fn invalidate_models_cache(digest: [u8; 32]) {
    lock(&PROBED).retain(|(key, _)| *key != digest);
    lock(&PROBED_USAGE).retain(|(key, _)| *key != digest);
}

fn cache_usage_entry(digest: [u8; 32], entry: ProbedUsage) {
    let mut cache = lock(&PROBED_USAGE);
    if let Some((_, existing)) = cache.iter_mut().find(|(key, _)| *key == digest) {
        *existing = entry;
        return;
    }
    if cache.len() >= MAX_CACHED_BINDINGS {
        cache.remove(0);
    }
    cache.push((digest, entry));
}

pub(crate) fn usage(binding: &AdmittedStandardAcpBinding) -> Option<UsageSnapshot> {
    let digest = binding.binding_digest();
    let ready = || match lock(&PROBED_USAGE).iter().find(|(key, _)| *key == digest) {
        Some((_, ProbedUsage::Usage(snapshot, at))) if at.elapsed() < USAGE_CACHE_TTL => {
            Some(Some(snapshot.clone()))
        }
        Some((_, ProbedUsage::Failed(at))) if at.elapsed() < RETRY_AFTER => Some(None),
        _ => None,
    };
    if let Some(known) = ready() {
        return known;
    }
    let _probing = lock(&PROBING_USAGE);
    if let Some(known) = ready() {
        return known;
    }
    if binding.revalidate().is_err() {
        return None;
    }
    let environment = binding_environment(binding)?;
    let usage_args = [
        OsString::from("-p"),
        OsString::from("/usage"),
        OsString::from("--output-format"),
        OsString::from("json"),
    ];
    let mut probed = run_probe_command(
        &binding.candidate().runtime.path,
        &usage_args,
        &environment,
        PROBE_TIMEOUT,
    )
    .flatten()
    .and_then(|bytes| parse_usage_output(&bytes));

    if let Some(snapshot) = probed.as_mut() {
        let credits_args = [
            OsString::from("-p"),
            OsString::from("/credits"),
            OsString::from("--output-format"),
            OsString::from("json"),
        ];
        if let Some(credits) = run_probe_command(
            &binding.candidate().runtime.path,
            &credits_args,
            &environment,
            PROBE_TIMEOUT,
        )
        .flatten()
        .and_then(|bytes| parse_credits_output(&bytes))
        {
            snapshot.set_remaining_credits(Some(credits));
        }
    }

    let now = Instant::now();
    cache_usage_entry(
        digest,
        probed.clone().map_or_else(
            || ProbedUsage::Failed(now),
            |snapshot| ProbedUsage::Usage(snapshot, now),
        ),
    );
    probed
}

pub(crate) fn known_usage(binding: &AdmittedStandardAcpBinding) -> Option<UsageSnapshot> {
    let digest = binding.binding_digest();
    match lock(&PROBED_USAGE).iter().find(|(key, _)| *key == digest) {
        Some((_, ProbedUsage::Usage(snapshot, _))) => Some(snapshot.clone()),
        _ => None,
    }
}

pub(crate) fn models(binding: &AdmittedStandardAcpBinding) -> Option<Vec<ModelOption>> {
    let digest = binding.binding_digest();
    let ready = || match lock(&PROBED).iter().find(|(key, _)| *key == digest) {
        Some((_, Probed::Models(models))) => Some(Some(models.clone())),
        Some((_, Probed::Failed(at, _))) if at.elapsed() < RETRY_AFTER => Some(None),
        _ => None,
    };
    if let Some(known) = ready() {
        return known;
    }
    let _probing = lock(&PROBING);
    if let Some(known) = ready() {
        return known;
    }
    if binding.revalidate().is_err() {
        return None;
    }
    let environment = binding_environment(binding)?;
    let started = run_probe_command(
        &binding.candidate().runtime.path,
        &[OsString::from("models")],
        &environment,
        PROBE_TIMEOUT,
    );
    let was_started = started.is_some();
    let probed = started
        .flatten()
        .map(|bytes| parse_models_output(&bytes))
        .filter(|list| !list.is_empty());
    cache_entry(
        digest,
        probed.clone().map_or_else(
            || Probed::Failed(Instant::now(), was_started),
            Probed::Models,
        ),
    );
    probed
}

pub(crate) fn known_models(binding: &AdmittedStandardAcpBinding) -> Option<Vec<ModelOption>> {
    let digest = binding.binding_digest();
    match lock(&PROBED).iter().find(|(key, _)| *key == digest) {
        Some((_, Probed::Models(models))) => Some(models.clone()),
        _ => None,
    }
}

pub(crate) fn listing_failed(binding: &AdmittedStandardAcpBinding) -> bool {
    let digest = binding.binding_digest();
    matches!(
        lock(&PROBED).iter().find(|(key, _)| *key == digest),
        Some((_, Probed::Failed(_, true)))
    )
}

pub(crate) fn binding_environment(
    binding: &AdmittedStandardAcpBinding,
) -> Option<Vec<(OsString, OsString)>> {
    let mut entries = launch_environment(binding.profile(), |key| std::env::var_os(key))?;
    extend_passthrough(&mut entries, &binding.extension().passthrough_env, |key| {
        std::env::var_os(key)
    });
    Some(entries)
}

pub(crate) fn profile_directory(environment: &[(OsString, OsString)]) -> Option<PathBuf> {
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let path = environment
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| PathBuf::from(value))
        .filter(|path| path.is_absolute() && path.is_dir())?;
    #[cfg(windows)]
    if !matches!(
        path.components().next(),
        Some(std::path::Component::Prefix(prefix))
            if matches!(
                prefix.kind(),
                std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
            )
    ) {
        return None;
    }
    Some(path)
}

/// Returns `None` when the process could not be started, `Some(None)` when the
/// process ran and failed/timed out/overflowed, and `Some(Some(stdout))` on success.
fn run_probe_command(
    executable: &Path,
    args: &[OsString],
    environment: &[(OsString, OsString)],
    timeout: Duration,
) -> Option<Option<Vec<u8>>> {
    let cwd = profile_directory(environment)?;
    let mut spawned = spawn_contained(executable, args, environment, &cwd, false, true)?;
    let stdout = spawned.child.stdout.take()?;
    let stderr = spawned.child.stderr.take()?;
    let (stdout_tx, stdout_rx) = mpsc::sync_channel(1);
    let (stderr_tx, stderr_rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let _ = stdout_tx.send(read_bounded(stdout, PROBE_OUTPUT_BYTES_MAX));
    });
    thread::spawn(move || {
        let _ = stderr_tx.send(read_bounded(stderr, PROBE_OUTPUT_BYTES_MAX));
    });
    let deadline = Instant::now() + timeout;
    let Some(status) = wait_before(&mut spawned.child, deadline) else {
        return Some(None);
    };
    let result = if status.success() {
        let out = stdout_rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .ok();
        let err = stderr_rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .ok();
        match (out, err) {
            (Some((bytes, false)), Some((_, false))) => Some(bytes),
            _ => None,
        }
    } else {
        None
    };
    Some(result)
}

#[cfg(windows)]
type ContainedTree = ProcessTree;
#[cfg(unix)]
type ContainedTree = Option<ProcessGroup>;

pub(super) struct ContainedChild {
    pub(super) child: Child,
    tree: Option<ContainedTree>,
}

impl Drop for ContainedChild {
    fn drop(&mut self) {
        if let Some(tree) = self.tree.take() {
            reap_contained(&mut self.child, tree, PROBE_REAP_TIMEOUT);
        }
    }
}

pub(super) fn spawn_contained(
    executable: &Path,
    args: &[OsString],
    environment: &[(OsString, OsString)],
    cwd: &Path,
    pipe_stdin: bool,
    pipe_stderr: bool,
) -> Option<ContainedChild> {
    let mut command = Command::new(executable);
    command
        .args(args)
        .env_clear()
        .envs(environment.iter().cloned())
        .current_dir(cwd)
        .stdin(if pipe_stdin {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(if pipe_stderr {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(
            sage_process::console::CREATION_FLAGS | sage_process::process_tree::CREATION_FLAGS,
        );
        let mut child = command.spawn().ok()?;
        let Ok(tree) = ProcessTree::contain_blocking(&child) else {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        };
        Some(ContainedChild {
            child,
            tree: Some(tree),
        })
    }
    #[cfg(unix)]
    {
        sage_process::process_group::isolate(&mut command);
        let child = command.spawn().ok()?;
        let group = ProcessGroup::led_by(child.id()).ok();
        Some(ContainedChild {
            child,
            tree: Some(group),
        })
    }
}

fn reap_contained(child: &mut Child, tree: ContainedTree, grace: Duration) {
    if wait_before(child, Instant::now() + grace).is_none() {
        #[cfg(windows)]
        {
            let _ = tree.terminate();
        }
        #[cfg(unix)]
        if let Some(group) = tree {
            group.terminate();
        }
        let _ = child.kill();
        let _ = wait_before(child, Instant::now() + grace);
    }
    #[cfg(windows)]
    tree.close();
}

fn wait_before(child: &mut Child, deadline: Instant) -> Option<std::process::ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(PROBE_POLL_INTERVAL),
            Ok(None) | Err(_) => return None,
        }
    }
}

fn read_bounded(mut stream: impl Read, limit: usize) -> (Vec<u8>, bool) {
    let mut bytes = Vec::with_capacity(limit.min(8 * 1024));
    let mut truncated = false;
    let mut buf = [0_u8; 8 * 1024];
    while let Ok(read) = stream.read(&mut buf) {
        if read == 0 {
            break;
        }
        let keep = limit.saturating_sub(bytes.len()).min(read);
        bytes.extend_from_slice(&buf[..keep]);
        truncated |= keep < read;
    }
    (bytes, truncated)
}
