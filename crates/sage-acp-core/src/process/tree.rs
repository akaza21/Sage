use std::{
    fs::File,
    io::Read,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use sage_core::limits::LIMITS;
use sage_process::error::LaunchError;

use super::{
    TreeCapacityLease,
    graceful_exit::{exits_by, grace_before},
    native_tree::NativeTree,
    output_settle::settle_output_before,
    stderr::StderrDrain,
    supervisor::{LaunchSpec, TerminationRecord, TreeExit, ZeroProcessToken},
};
use crate::{
    redaction::{SafeDiagnostic, SafeStderrDiagnostic, StderrRing},
    transport::{
        Frame, FrameError, FrameWriteOutcome, IncrementalFrameDecoder, OutboundFrame,
        write_json_line_blocking,
    },
};

/// Independently owned stdin authority. Blocking writes never hold the tree
/// control lock, so cancellation can always dispatch concurrently.
pub struct StdinEndpoint(Option<File>);

impl StdinEndpoint {
    pub fn write_frame(&mut self, frame: &OutboundFrame) -> FrameWriteOutcome {
        self.0
            .as_mut()
            .map_or(FrameWriteOutcome::ZeroByteFailure, |stdin| {
                write_json_line_blocking(stdin, frame)
            })
    }

    pub fn close(&mut self) {
        self.0.take();
    }
}

/// Independently owned bounded stdout reader.
pub struct StdoutEndpoint {
    stdout: File,
    decoder: IncrementalFrameDecoder,
}

impl StdoutEndpoint {
    pub fn read(&mut self, target: &mut [u8]) -> Result<usize, LaunchError> {
        if target.len() as u64 > LIMITS.wire.frame_bytes {
            return Err(LaunchError::StdioLimit);
        }
        self.stdout.read(target).map_err(|_| LaunchError::Io)
    }

    pub fn read_frame(&mut self) -> Result<Option<Frame>, FrameError> {
        self.decoder.read_frame(&mut self.stdout)
    }
}

pub struct RunningTree {
    stdin: StdinEndpoint,
    stdout: StdoutEndpoint,
    pub(super) control: TreeControl,
}

impl RunningTree {
    pub(super) fn new(
        stdin: File,
        stdout: File,
        spec: &LaunchSpec,
        lease: TreeCapacityLease,
        root: NativeTree,
        stderr: StderrDrain,
    ) -> Self {
        Self {
            stdin: StdinEndpoint(Some(stdin)),
            stdout: StdoutEndpoint {
                stdout,
                decoder: IncrementalFrameDecoder::new(),
            },
            control: TreeControl(Arc::new(Tree {
                root,
                stderr,
                lease: Mutex::new(Some(lease)),
                termination: Mutex::default(),
                runtime_epoch: spec.runtime_epoch,
                terminate_within: Duration::from_millis(spec.deadlines.terminate_ms),
                cleanup_latest: spec.absolute_cleanup_deadline,
            })),
        }
    }

    pub fn into_parts(self) -> (StdinEndpoint, StdoutEndpoint, TreeControl) {
        (self.stdin, self.stdout, self.control)
    }
}

#[derive(Clone)]
pub struct TreeControl(pub(super) Arc<Tree>);

pub(super) struct Tree {
    pub(super) root: NativeTree,
    pub(super) stderr: StderrDrain,
    lease: Mutex<Option<TreeCapacityLease>>,
    termination: Mutex<TerminationRecord>,
    runtime_epoch: u64,
    terminate_within: Duration,
    cleanup_latest: Option<Instant>,
}

impl TreeControl {
    pub fn log_wait_handle_observation(&self, checkpoint: &'static str) {
        self.0.root.log_observation(checkpoint);
    }

    #[cfg(any(debug_assertions, feature = "diagnostics"))]
    pub fn process_identity_receipt(&self) -> Result<super::ProcessIdentityReceipt, LaunchError> {
        self.0.root.identity_receipt(self.0.runtime_epoch)
    }

    /// Dispatches termination without touching stdin/stdout or waiting for a
    /// blocked reader. Completion is observed separately through a wait.
    pub fn request_termination(&self, reason: TreeExit) -> Result<(), LaunchError> {
        self.0
            .termination
            .lock()?
            .request_now(reason, || self.own_exit());
        self.0.root.kill()
    }

    /// Records `reason` and leaves the root, whose stdin the caller has
    /// already closed, `grace` to exit on its own. The next wait for the tree
    /// kills it if the root is still running then.
    pub fn request_graceful_termination(
        &self,
        reason: TreeExit,
        grace: Duration,
    ) -> Result<(), LaunchError> {
        self.request_graceful_termination_until(reason, Instant::now() + grace)
    }

    pub(crate) fn request_graceful_termination_until(
        &self,
        reason: TreeExit,
        kill_at: Instant,
    ) -> Result<(), LaunchError> {
        self.0
            .termination
            .lock()?
            .request_graceful(reason, || self.own_exit(), kill_at);
        Ok(())
    }

    /// The root's own exit status when it ended before Sage first requested
    /// termination; `None` while it runs or once Sage ended it.
    pub fn exit_before_termination(&self) -> Result<Option<TreeExit>, LaunchError> {
        let termination = self.0.termination.lock()?;
        Ok(termination.exit_before_request(|| self.own_exit()))
    }

    pub fn native_exit_code_if_exited(&self) -> Result<Option<i32>, LaunchError> {
        Ok(match self.0.root.try_exit()? {
            Some(TreeExit::Exited { code }) => code,
            _ => None,
        })
    }

    pub fn stderr_summary(&self) -> Result<SafeDiagnostic, LaunchError> {
        self.0.stderr.read(StderrRing::safe_summary)
    }

    pub fn stderr_diagnostic(&self) -> Result<SafeStderrDiagnostic, LaunchError> {
        self.0.stderr.read(StderrRing::safe_diagnostic)
    }

    pub fn stderr_watermark(&self) -> Option<u64> {
        self.0.stderr.read(StderrRing::watermark).ok()
    }

    /// The harness's JSON-RPC stderr error written at or after `watermark`,
    /// read once the drain settles or `deadline` passes.
    pub fn harness_error(&self, deadline: Instant, watermark: u64) -> Option<String> {
        let _ = self.0.stderr.wait_until(deadline);
        let diagnostic = self
            .0
            .stderr
            .read(|ring| ring.safe_diagnostic_since(watermark))
            .ok()?;
        diagnostic.json_rpc_error_message().map(str::to_owned)
    }

    pub fn last_words(&self, deadline: Instant) -> Option<String> {
        self.exit_before_termination().ok()??;
        let _ = self.0.stderr.wait_until(deadline);
        self.0.stderr.read(StderrRing::last_words).ok()?
    }

    pub fn wait_root_exit(&self) -> Result<TreeExit, LaunchError> {
        let deadline = self.native_wait_deadline()?;
        if cfg!(windows) {
            self.root_exit_by(deadline)
        } else {
            self.zero_by(deadline)
        }
    }

    pub fn observe_root_exit(&self) -> Result<TreeExit, LaunchError> {
        self.0.root.wait_exit(None)?;
        self.wait_root_exit()
    }

    pub fn wait_zero(&self) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        let exit = self.zero_by(self.native_wait_deadline()?)?;
        Ok((exit, ZeroProcessToken::new(self.0.runtime_epoch)))
    }

    pub fn wait_zero_before(
        &self,
        deadline: Instant,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        let exit = self.zero_by(deadline.min(self.native_wait_deadline()?))?;
        Ok((exit, ZeroProcessToken::new(self.0.runtime_epoch)))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn terminate_zero(
        &self,
        reason: TreeExit,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        self.terminate_zero_before(reason, Instant::now() + self.0.terminate_within)
    }

    pub fn terminate_zero_before(
        &self,
        reason: TreeExit,
        deadline: Instant,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        self.request_termination(reason)?;
        self.wait_zero_before(deadline)
    }

    #[cfg(test)]
    pub(crate) fn root_has_exited(&self) -> bool {
        self.own_exit().is_some()
    }

    fn own_exit(&self) -> Option<TreeExit> {
        self.0.root.try_exit().ok().flatten()
    }

    /// The native bound on a wait for the tree, past any pending grace.
    fn native_wait_deadline(&self) -> Result<Instant, LaunchError> {
        let termination = self.0.termination.lock()?;
        Ok(termination.wait_deadline(self.0.terminate_within))
    }

    fn zero_by(&self, deadline: Instant) -> Result<TreeExit, LaunchError> {
        let exit = self.root_exit_by(deadline)?;
        self.0.converge(deadline)?;
        Ok(exit)
    }

    fn root_exit_by(&self, deadline: Instant) -> Result<TreeExit, LaunchError> {
        self.finish_grace(deadline)?;
        let own = self.0.root.wait_exit(Some(deadline))?;
        Ok(self.0.termination.lock()?.requested().unwrap_or(own))
    }

    /// When this wait lasts past a pending grace, lets the grace run out and
    /// kills the tree then if the root has not exited by itself.
    fn finish_grace(&self, deadline: Instant) -> Result<(), LaunchError> {
        let grace = self.0.termination.lock()?.claim_grace(deadline);
        let Some(kill_at) = grace else {
            return Ok(());
        };
        if exits_by(kill_at, || !matches!(self.0.root.try_exit(), Ok(None))) {
            return Ok(());
        }
        self.0.root.kill()
    }
}

/// Ends a supervised harness whose stdin the caller has closed after work
/// that finished cleanly: it is left the grace that fits before `deadline`
/// to exit on its own, then the tree is killed, and zero is proven by
/// `deadline`.
pub fn end_tree_before(
    control: &TreeControl,
    reason: TreeExit,
    deadline: Instant,
) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
    // An absolute end no later than `deadline`, so the wait below always
    // claims the grace and kills the tree, however late this thread runs.
    let kill_at = (Instant::now() + grace_before(deadline)).min(deadline);
    control.request_graceful_termination_until(reason, kill_at)?;
    control.wait_zero_before(deadline)
}

impl Tree {
    fn converge(&self, deadline: Instant) -> Result<(), LaunchError> {
        let mut lease = self.lease.lock()?;
        let Some(held) = lease.as_mut() else {
            return Ok(());
        };
        self.root.settle(deadline)?;
        settle_output_before(deadline, |settled| self.stderr.wait_until(settled))?;
        held.release_active_after_zero()?;
        *lease = None;
        Ok(())
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        if matches!(self.lease.get_mut(), Ok(None)) {
            return;
        }
        let killed = self.root.kill();
        if cfg!(windows) && killed.is_ok() {
            let _ = self.converge(cleanup_deadline(self.terminate_within, self.cleanup_latest));
        }
    }
}

pub(super) fn cleanup_deadline(within: Duration, latest: Option<Instant>) -> Instant {
    let deadline = Instant::now() + within;
    latest.map_or(deadline, |latest| deadline.min(latest))
}
