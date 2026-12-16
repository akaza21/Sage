use std::{
    ffi::OsString,
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use sage_domain::harness::ModelOption;
use serde::{Deserialize, Serialize};

use sage_acp_core::{
    BINARY_PROBE_FAILURE_BACKOFF_MS, BinaryFileIdentity, lock, now_epoch_ms, read_binary_identity,
    write_json_atomic,
};
#[cfg(unix)]
use sage_process::process_group::ProcessGroup;
#[cfg(windows)]
use sage_process::process_tree::ProcessTree;

use super::{
    AdmittedStandardAcpBinding,
    antigravity_models::parse_models_output,
    environment::{extend_passthrough, launch_environment},
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const PROBE_REAP_TIMEOUT: Duration = Duration::from_millis(250);
const PROBE_POLL_INTERVAL: Duration = Duration::from_millis(5);
const PROBE_OUTPUT_BYTES_MAX: usize = 64 * 1024;
pub(super) const MAX_CACHED_BINDINGS: usize = 8;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedModelsEntry {
    #[serde(flatten)]
    id: BinaryFileIdentity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    models: Option<Vec<ModelOption>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed_at_ms: Option<u64>,
    #[serde(default)]
    was_started: bool,
}

#[derive(Default)]
struct ModelsCacheState {
    persist_path: Option<PathBuf>,
    loaded: bool,
    entries: Vec<PersistedModelsEntry>,
}

static PROBED: Mutex<ModelsCacheState> = Mutex::new(ModelsCacheState {
    persist_path: None,
    loaded: false,
    entries: Vec::new(),
});
static PROBING: Mutex<()> = Mutex::new(());

fn ensure_loaded(state: &mut ModelsCacheState) {
    if state.loaded {
        return;
    }
    state.loaded = true;
    let Some(path) = state.persist_path.as_ref() else {
        return;
    };
    if let Ok(raw) = fs::read_to_string(path)
        && let Ok(list) = serde_json::from_str::<Vec<PersistedModelsEntry>>(&raw)
    {
        state.entries = list.into_iter().take(MAX_CACHED_BINDINGS).collect();
    }
}

fn persist_cache(state: &ModelsCacheState) {
    let Some(path) = state.persist_path.as_ref() else {
        return;
    };
    if let Ok(json) = serde_json::to_string(
        &state
            .entries
            .iter()
            .take(MAX_CACHED_BINDINGS)
            .collect::<Vec<_>>(),
    ) {
        write_json_atomic(path, &json);
    }
}

/// Configures the persisted binary-identity cache path for `agy models` (`T5`).
pub fn configure_antigravity_models_cache_path(path: PathBuf) {
    let mut state = lock(&PROBED);
    if state.persist_path.as_ref() != Some(&path) {
        state.persist_path = Some(path);
        state.loaded = false;
        state.entries.clear();
    }
}

pub(crate) fn invalidate_models_cache(_digest: [u8; 32]) {
    let mut state = lock(&PROBED);
    state.loaded = true;
    if !state.entries.is_empty() {
        state.entries.clear();
        persist_cache(&state);
    }
}

fn lookup_cached(id: &BinaryFileIdentity) -> Option<Option<Vec<ModelOption>>> {
    let mut state = lock(&PROBED);
    ensure_loaded(&mut state);
    let entry = state.entries.iter().find(|e| &e.id == id)?;
    if let Some(models) = entry.models.as_ref() {
        return Some(Some(models.clone()));
    }
    if let Some(at) = entry.failed_at_ms
        && now_epoch_ms().saturating_sub(at) < BINARY_PROBE_FAILURE_BACKOFF_MS
    {
        return Some(None);
    }
    None
}

pub(crate) fn models(binding: &AdmittedStandardAcpBinding) -> Option<Vec<ModelOption>> {
    let id = read_binary_identity(&binding.candidate().runtime.path)?;
    if let Some(known) = lookup_cached(&id) {
        return known;
    }
    let _probing = lock(&PROBING);
    if let Some(known) = lookup_cached(&id) {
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
    let entry = PersistedModelsEntry {
        id: id.clone(),
        models: probed.clone(),
        failed_at_ms: probed.is_none().then(now_epoch_ms),
        was_started,
    };
    let mut state = lock(&PROBED);
    ensure_loaded(&mut state);
    state.entries.retain(|e| e.id != id);
    if state.entries.len() >= MAX_CACHED_BINDINGS {
        state.entries.remove(0);
    }
    state.entries.push(entry);
    persist_cache(&state);
    probed
}

pub(crate) fn known_models(binding: &AdmittedStandardAcpBinding) -> Option<Vec<ModelOption>> {
    let id = read_binary_identity(&binding.candidate().runtime.path)?;
    lookup_cached(&id).flatten()
}

pub(crate) fn listing_failed(binding: &AdmittedStandardAcpBinding) -> bool {
    let Some(id) = read_binary_identity(&binding.candidate().runtime.path) else {
        return false;
    };
    let mut state = lock(&PROBED);
    ensure_loaded(&mut state);
    state
        .entries
        .iter()
        .find(|e| e.id == id)
        .is_some_and(|e| e.models.is_none() && e.was_started)
}

pub fn binding_environment(
    binding: &AdmittedStandardAcpBinding,
) -> Option<Vec<(OsString, OsString)>> {
    let mut entries = launch_environment(binding.profile(), |key| std::env::var_os(key))?;
    extend_passthrough(&mut entries, &binding.extension().passthrough_env, |key| {
        std::env::var_os(key)
    });
    Some(entries)
}

pub fn profile_directory(environment: &[(OsString, OsString)]) -> Option<PathBuf> {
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

pub(super) enum ProbeOutput {
    Success(Vec<u8>),
    NonZero { stdout: Vec<u8>, stderr: Vec<u8> },
    TimedOut { stdout: Vec<u8>, stderr: Vec<u8> },
    Failed,
}

pub(super) fn run_probe_with_stderr(
    executable: &Path,
    args: &[OsString],
    environment: &[(OsString, OsString)],
    timeout: Duration,
) -> ProbeOutput {
    let Some(cwd) = profile_directory(environment) else {
        return ProbeOutput::Failed;
    };
    let Some(mut spawned) = spawn_contained(executable, args, environment, &cwd, false, true)
    else {
        return ProbeOutput::Failed;
    };
    let (Some(stdout), Some(stderr)) = (spawned.child.stdout.take(), spawned.child.stderr.take())
    else {
        return ProbeOutput::Failed;
    };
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
        // Drop `spawned` directly without pre-killing the child so `reap_contained`
        // terminates the entire Unix process group / Windows Job Object cleanly.
        drop(spawned);
        let drain = Duration::from_millis(250);
        let stdout = stdout_rx
            .recv_timeout(drain)
            .ok()
            .map(|(b, _)| b)
            .unwrap_or_default();
        let stderr = stderr_rx
            .recv_timeout(drain)
            .ok()
            .map(|(b, _)| b)
            .unwrap_or_default();
        return ProbeOutput::TimedOut { stdout, stderr };
    };
    let out = stdout_rx
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok();
    let err = stderr_rx
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok();
    match (status.success(), out, err) {
        (true, Some((bytes, false)), _) => ProbeOutput::Success(bytes),
        (false, Some((stdout, _)), Some((stderr, _))) => ProbeOutput::NonZero { stdout, stderr },
        _ => ProbeOutput::Failed,
    }
}

pub(super) fn run_probe_command(
    executable: &Path,
    args: &[OsString],
    environment: &[(OsString, OsString)],
    timeout: Duration,
) -> Option<Option<Vec<u8>>> {
    match run_probe_with_stderr(executable, args, environment, timeout) {
        ProbeOutput::Success(bytes) => Some(Some(bytes)),
        ProbeOutput::NonZero { .. } | ProbeOutput::TimedOut { .. } => Some(None),
        ProbeOutput::Failed => None,
    }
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
        let mut child = sage_process::spawn::spawn_std(&mut command).ok()?;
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
