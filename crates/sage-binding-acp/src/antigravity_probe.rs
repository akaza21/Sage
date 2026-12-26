use std::{
    ffi::OsString,
    fs,
    io::Read,
    path::PathBuf,
    process::{Child, Command, ExitStatus, Stdio},
    sync::{Mutex, MutexGuard, mpsc},
    thread,
    time::{Duration, Instant},
};

use sage_domain::harness::ModelOption;
use serde::{Deserialize, Serialize};

use sage_acp_core::{
    BINARY_PROBE_FAILURE_BACKOFF_MS, BinaryFileIdentity, known_or_probe, now_epoch_ms,
    read_binary_identity, write_json_atomic,
};
use sage_core::sync::lock;
#[cfg(unix)]
use sage_process::process_group::ProcessGroup as ContainedTree;
#[cfg(windows)]
use sage_process::process_tree::ProcessTree as ContainedTree;

use super::{
    AdmittedStandardAcpBinding, antigravity_models::parse_models_output,
    environment::launch_environment,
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

impl ModelsCacheState {
    fn persist(&self) {
        if let Some(path) = &self.persist_path
            && let Ok(json) = serde_json::to_string(&self.entries)
        {
            write_json_atomic(path, &json);
        }
    }
}

fn loaded_cache() -> MutexGuard<'static, ModelsCacheState> {
    let mut state = lock(&PROBED);
    if !std::mem::replace(&mut state.loaded, true)
        && let Some(path) = &state.persist_path
        && let Ok(raw) = fs::read_to_string(path)
        && let Ok(mut list) = serde_json::from_str::<Vec<PersistedModelsEntry>>(&raw)
    {
        list.truncate(MAX_CACHED_BINDINGS);
        state.entries = list;
    }
    state
}

/// Configures the persisted binary-identity cache path for `agy models` (`T5`).
pub fn configure_antigravity_models_cache_path(path: PathBuf) {
    let mut state = lock(&PROBED);
    if state.persist_path.as_ref() != Some(&path) {
        *state = ModelsCacheState {
            persist_path: Some(path),
            ..ModelsCacheState::default()
        };
    }
}

pub(crate) fn invalidate_models_cache() {
    let mut state = lock(&PROBED);
    state.loaded = true;
    if !state.entries.is_empty() {
        state.entries.clear();
        state.persist();
    }
}

fn lookup_cached(id: &BinaryFileIdentity) -> Option<Option<Vec<ModelOption>>> {
    let state = loaded_cache();
    let entry = state.entries.iter().find(|entry| entry.id == *id)?;
    let failed_recently = || {
        entry
            .failed_at_ms
            .is_some_and(|at| now_epoch_ms().saturating_sub(at) < BINARY_PROBE_FAILURE_BACKOFF_MS)
    };
    (entry.models.is_some() || failed_recently()).then(|| entry.models.clone())
}

pub(crate) fn models(binding: &AdmittedStandardAcpBinding) -> Option<Vec<ModelOption>> {
    let id = read_binary_identity(&binding.candidate().runtime.path)?;
    known_or_probe(
        &PROBING,
        || lookup_cached(&id),
        || probe_models(binding, &id),
    )
}

fn probe_models(
    binding: &AdmittedStandardAcpBinding,
    id: &BinaryFileIdentity,
) -> Option<Vec<ModelOption>> {
    binding.revalidate().ok()?;
    let output = run_probe(binding, &["models"], PROBE_TIMEOUT);
    let was_started = !matches!(output, ProbeOutput::Failed);
    let probed = output
        .success()
        .map(|bytes| parse_models_output(&bytes))
        .filter(|list| !list.is_empty());
    let mut state = loaded_cache();
    state.entries.retain(|entry| entry.id != *id);
    if state.entries.len() >= MAX_CACHED_BINDINGS {
        state.entries.remove(0);
    }
    state.entries.push(PersistedModelsEntry {
        id: id.clone(),
        models: probed.clone(),
        failed_at_ms: probed.is_none().then(now_epoch_ms),
        was_started,
    });
    state.persist();
    probed
}

pub(crate) fn known_models(binding: &AdmittedStandardAcpBinding) -> Option<Vec<ModelOption>> {
    let id = read_binary_identity(&binding.candidate().runtime.path)?;
    lookup_cached(&id).flatten()
}

pub fn binding_environment(binding: &AdmittedStandardAcpBinding) -> Vec<(OsString, OsString)> {
    launch_environment(binding.profile())
}

pub fn profile_directory(environment: &[(OsString, OsString)]) -> Option<PathBuf> {
    let path = sage_acp_core::profile_directory(environment)?;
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
    Unsuccessful { stdout: Vec<u8>, stderr: Vec<u8> },
    Failed,
}

impl ProbeOutput {
    pub(super) fn success(self) -> Option<Vec<u8>> {
        match self {
            Self::Success(bytes) => Some(bytes),
            _ => None,
        }
    }
}

pub(super) fn run_probe(
    binding: &AdmittedStandardAcpBinding,
    args: &[&str],
    timeout: Duration,
) -> ProbeOutput {
    let args = args.iter().map(OsString::from).collect::<Vec<_>>();
    let Some(mut spawned) = ContainedChild::spawn(binding, &args, Stdio::null(), Stdio::piped())
    else {
        return ProbeOutput::Failed;
    };
    let child = &mut spawned.child;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return ProbeOutput::Failed;
    };
    let (stdout, stderr) = (read_aside(stdout), read_aside(stderr));
    let deadline = Instant::now() + timeout;
    let Some(status) = wait_before(child, deadline) else {
        // Drop `spawned` without killing the child first, so that its drop ends
        // the entire Unix process group / Windows Job Object cleanly.
        drop(spawned);
        let read = |stream: mpsc::Receiver<(Vec<u8>, bool)>| {
            let received = stream.recv_timeout(PROBE_REAP_TIMEOUT);
            received.map(|(bytes, _)| bytes).unwrap_or_default()
        };
        return ProbeOutput::Unsuccessful {
            stdout: read(stdout),
            stderr: read(stderr),
        };
    };
    let read = |stream: mpsc::Receiver<(Vec<u8>, bool)>| {
        stream.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    };
    match (status.success(), read(stdout), read(stderr)) {
        (true, Ok((bytes, false)), _) => ProbeOutput::Success(bytes),
        (false, Ok((stdout, _)), Ok((stderr, _))) => ProbeOutput::Unsuccessful { stdout, stderr },
        _ => ProbeOutput::Failed,
    }
}

pub(super) struct ContainedChild {
    pub(super) child: Child,
    tree: Option<ContainedTree>,
}

impl ContainedChild {
    pub(super) fn spawn(
        binding: &AdmittedStandardAcpBinding,
        args: &[OsString],
        stdin: Stdio,
        stderr: Stdio,
    ) -> Option<Self> {
        let environment = binding_environment(binding);
        let mut command = Command::new(&binding.candidate().runtime.path);
        command
            .args(args)
            .current_dir(profile_directory(&environment)?)
            .env_clear()
            .envs(environment)
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(stderr);
        let child = sage_process::spawn::spawn_suspended_std(&mut command).ok()?;
        #[cfg(windows)]
        let tree = ContainedTree::contain_blocking(&child);
        #[cfg(unix)]
        let tree = ContainedTree::led_by(child.id());
        let mut contained = Self {
            child,
            tree: tree.ok(),
        };
        if cfg!(windows) && contained.tree.is_none() {
            let _ = contained.child.kill();
            return None;
        }
        Some(contained)
    }
}

impl Drop for ContainedChild {
    fn drop(&mut self) {
        if wait_before(&mut self.child, Instant::now() + PROBE_REAP_TIMEOUT).is_none() {
            if let Some(tree) = &self.tree {
                tree.terminate();
            }
            let _ = self.child.kill();
            wait_before(&mut self.child, Instant::now() + PROBE_REAP_TIMEOUT);
        }
    }
}

fn wait_before(child: &mut Child, deadline: Instant) -> Option<ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(None) if Instant::now() < deadline => thread::sleep(PROBE_POLL_INTERVAL),
            waited => return waited.ok().flatten(),
        }
    }
}

fn read_aside(mut stream: impl Read + Send + 'static) -> mpsc::Receiver<(Vec<u8>, bool)> {
    let (sender, receiver) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = (&mut stream)
            .take(PROBE_OUTPUT_BYTES_MAX as u64)
            .read_to_end(&mut bytes);
        let beyond = std::io::copy(&mut stream, &mut std::io::sink());
        let _ = sender.send((bytes, !matches!(beyond, Ok(0))));
    });
    receiver
}
