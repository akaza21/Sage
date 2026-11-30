//! Codex lists its models through `model/list` without a signed-in account
//! or a Project, so the installed build is probed the way discovery reads a
//! Project's catalog, from the user's profile folder.

use std::{
    ffi::OsString,
    io::{self, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use sage_acp_protocol::{contract::RuntimeEpoch, usage::UsageSnapshot};
use sage_domain::harness::ModelOption;
#[cfg(unix)]
use sage_process::process_group::ProcessGroup as ProbeTree;
#[cfg(windows)]
use sage_process::process_tree::ProcessTree as ProbeTree;

use super::{
    CodexDiscoveryProtocol,
    runner::{
        CodexDiscoveryDeadline, CodexDiscoveryRunError, DiscoveryTransport, DiscoveryZeroProcess,
        RevalidationCheckpoint,
    },
    usage_probe::{run_discovery_protocol_with_usage, run_usage_only},
};
use crate::acp::{
    bindings::codex::AdmittedCodexBinding,
    ipc::CodexDiscoveryModel,
    transport::{Frame, FrameError, FrameWriteOutcome, OutboundFrame},
};

mod catalog;
mod frames;
#[cfg(test)]
mod tests;

pub(crate) use catalog::CodexModelCatalog;

/// How long a probe whose stdin is closed may take to end its output before
/// it is killed.
const EXIT_GRACE: Duration = Duration::from_secs(2);
/// How often teardown asks whether the probe's processes have ended.
const SETTLE_POLL: Duration = Duration::from_millis(5);
/// Startup output and four catalog pages; this bounds a misbehaving CLI.
const PROBE_BYTES: u64 = 4 * 1024 * 1024;
/// Time kept before the cleanup deadline to stop a reader whose output a
/// process outside the probe's tree still holds open.
const READER_STOP: Duration = Duration::from_millis(200);
/// Probe resources left unreleased at once, reader threads and roots left to
/// a reaper; no probe starts while this many remain, so a CLI wedged in the
/// kernel or one whose descendant escapes with its output cannot leak threads.
const MAX_UNRESOLVED: usize = 4;
/// The probe owns no session, so its runtime epoch only pairs its own exit.
const PROBE_EPOCH: u64 = 1;

fn probe(
    binding: &AdmittedCodexBinding,
    deadline: CodexDiscoveryDeadline,
    unresolved: &Arc<AtomicUsize>,
) -> Option<(Vec<ModelOption>, Option<UsageSnapshot>)> {
    let mut transport = spawn_probe_transport(binding, deadline, unresolved)?;
    let runtime_epoch = RuntimeEpoch::new(PROBE_EPOCH).ok()?;
    let mut protocol = CodexDiscoveryProtocol::from_admitted_binding(binding, runtime_epoch);
    run_discovery_protocol_with_usage(&mut protocol, &mut transport, PROBE_EPOCH, deadline)
        .ok()
        .map(|(content, usage)| {
            let models = content
                .models
                .iter()
                .map(|model| (&CodexDiscoveryModel::from(model)).into())
                .collect();
            (models, usage)
        })
}

fn probe_usage_only(
    binding: &AdmittedCodexBinding,
    deadline: CodexDiscoveryDeadline,
    unresolved: &Arc<AtomicUsize>,
) -> Option<UsageSnapshot> {
    let mut transport = spawn_probe_transport(binding, deadline, unresolved)?;
    let runtime_epoch = RuntimeEpoch::new(PROBE_EPOCH).ok()?;
    let mut protocol = CodexDiscoveryProtocol::from_admitted_binding(binding, runtime_epoch);
    run_usage_only(&mut protocol, &mut transport, PROBE_EPOCH, deadline)
}

fn spawn_probe_transport<'a>(
    binding: &'a AdmittedCodexBinding,
    deadline: CodexDiscoveryDeadline,
    unresolved: &Arc<AtomicUsize>,
) -> Option<ProbeTransport<'a>> {
    if !binding.is_observed() || binding.is_desktop_fixture() {
        return None;
    }
    let left = unresolved.load(Ordering::Acquire);
    if left >= MAX_UNRESOLVED {
        tracing::warn!(
            unresolved = left,
            "Codex model probe skipped while earlier probe processes are still exiting"
        );
        return None;
    }
    binding.revalidate().ok()?;
    let environment: Vec<(OsString, OsString)> = binding
        .launch_environment()
        .iter()
        .map(|(key, value)| (OsString::from(key), OsString::from(value)))
        .collect();
    let mut command = Command::new(&binding.entrypoint().path);
    command
        .arg("app-server")
        .env_clear()
        .envs(environment.iter().cloned())
        .current_dir(profile_directory(&environment)?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    isolate(&mut command);
    ProbeTransport::spawn(
        command,
        binding,
        deadline.cleanup_end(),
        Arc::clone(unresolved),
    )
}

fn profile_directory(environment: &[(OsString, OsString)]) -> Option<PathBuf> {
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    environment
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| PathBuf::from(value))
        .filter(|path| path.is_absolute() && path.is_dir())
}

fn isolate(command: &mut Command) {
    #[cfg(unix)]
    sage_process::process_group::isolate(command);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(
            windows_sys::Win32::System::Threading::CREATE_NO_WINDOW
                | sage_process::process_tree::CREATION_FLAGS,
        );
    }
}

#[cfg(unix)]
fn contain(child: &Child) -> io::Result<ProbeTree> {
    ProbeTree::led_by(child.id())
}

#[cfg(windows)]
fn contain(child: &Child) -> io::Result<ProbeTree> {
    ProbeTree::contain_blocking(child)
}

struct Running {
    child: Child,
    tree: ProbeTree,
}

struct ProbeTransport<'a> {
    running: Option<Running>,
    stdin: Option<ChildStdin>,
    frames: mpsc::Receiver<Result<Option<Frame>, FrameError>>,
    reader: Option<frames::Reader>,
    binding: &'a AdmittedCodexBinding,
    cleanup_end: Instant,
    tree_empty: fn(&ProbeTree) -> bool,
    unresolved: Arc<AtomicUsize>,
}

impl<'a> ProbeTransport<'a> {
    fn spawn(
        mut command: Command,
        binding: &'a AdmittedCodexBinding,
        cleanup_end: Instant,
        unresolved: Arc<AtomicUsize>,
    ) -> Option<Self> {
        let mut child = command.spawn().ok()?;
        let tree = match contain(&child) {
            Ok(tree) => tree,
            Err(_) => {
                let _ = child.kill();
                reap_root(child, cleanup_end, &unresolved);
                return None;
            }
        };
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let (sender, frames) = mpsc::sync_channel(4);
        let mut transport = Self {
            running: Some(Running { child, tree }),
            stdin,
            frames,
            reader: None,
            binding,
            cleanup_end,
            tree_empty: ProbeTree::is_empty,
            unresolved,
        };
        let lease = frames::Lease::take(&transport.unresolved);
        transport.reader = Some(frames::spawn(stdout?, PROBE_BYTES, sender, lease).ok()?);
        Some(transport)
    }

    fn tear_down(&mut self, cleanup_end: Instant) -> Result<(), CodexDiscoveryRunError> {
        let Some(Running { mut child, tree }) = self.running.take() else {
            return Ok(());
        };
        self.stdin = None;
        let now = Instant::now();
        self.drain_output(now + EXIT_GRACE.min(cleanup_end.saturating_duration_since(now)));
        let tree_signalled = tree.terminate();
        let root_signalled = child.kill().is_ok();
        let zero = reap_root(child, cleanup_end, &self.unresolved)
            && settles_by(cleanup_end, || (self.tree_empty)(&tree));
        let drained =
            self.drain_output(cleanup_end.checked_sub(READER_STOP).unwrap_or(cleanup_end));
        if let Some(reader) = self.reader.take() {
            if !drained {
                reader.stop();
                self.drain_output(cleanup_end);
            }
            reader.release();
        }
        (tree_signalled && root_signalled && zero && drained)
            .then_some(())
            .ok_or(CodexDiscoveryRunError::Cleanup)
    }

    fn drain_output(&self, until: Instant) -> bool {
        loop {
            match self
                .frames
                .recv_timeout(until.saturating_duration_since(Instant::now()))
            {
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return true,
                Err(mpsc::RecvTimeoutError::Timeout) => return false,
            }
        }
    }
}

fn reap_root(mut child: Child, until: Instant, unresolved: &Arc<AtomicUsize>) -> bool {
    if settles_by(until, || matches!(child.try_wait(), Ok(Some(_)))) {
        return true;
    }
    let lease = frames::Lease::take(unresolved);
    let _ = thread::Builder::new().spawn(move || {
        let _lease = lease;
        let _ = child.wait();
    });
    false
}

fn settles_by(until: Instant, mut settled: impl FnMut() -> bool) -> bool {
    loop {
        if settled() {
            return true;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        thread::sleep(SETTLE_POLL.min(left));
    }
}

impl DiscoveryTransport for ProbeTransport<'_> {
    fn write(&mut self, frame: &OutboundFrame) -> FrameWriteOutcome {
        let Some(stdin) = self.stdin.as_mut() else {
            return FrameWriteOutcome::ZeroByteFailure;
        };
        let written = stdin
            .write_all(frame.payload())
            .and_then(|()| stdin.write_all(b"\n"))
            .and_then(|()| stdin.flush());
        match written {
            Ok(()) => FrameWriteOutcome::Complete,
            Err(_) => FrameWriteOutcome::ZeroByteFailure,
        }
    }

    fn read_frame(&mut self, timeout: Duration) -> Result<Option<Frame>, CodexDiscoveryRunError> {
        match self.frames.recv_timeout(timeout) {
            Ok(Ok(frame)) => Ok(frame),
            Ok(Err(_)) => Err(CodexDiscoveryRunError::Framing),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(CodexDiscoveryRunError::Timeout),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(CodexDiscoveryRunError::ReaderDisconnected)
            }
        }
    }

    fn revalidate(&self, _: RevalidationCheckpoint) -> Result<(), CodexDiscoveryRunError> {
        self.binding
            .revalidate()
            .map_err(|_| CodexDiscoveryRunError::Drift)
    }

    fn close_stdin(&mut self) {
        self.stdin = None;
    }

    fn terminate_zero(
        &mut self,
        _: bool,
        deadline: CodexDiscoveryDeadline,
    ) -> Result<DiscoveryZeroProcess, CodexDiscoveryRunError> {
        self.tear_down(deadline.cleanup_end())?;
        Ok(DiscoveryZeroProcess::reaped(PROBE_EPOCH))
    }
}

impl Drop for ProbeTransport<'_> {
    fn drop(&mut self) {
        let _ = self.tear_down(self.cleanup_end);
    }
}
