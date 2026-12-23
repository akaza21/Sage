#[cfg(any(debug_assertions, feature = "diagnostics", feature = "fixture"))]
use std::sync::OnceLock;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Threading::{GetExitCodeProcess, GetProcessId};

use crate::redaction::{SafeDiagnostic, SafeStderrDiagnostic};

use super::artifact::VerifiedArtifact;
use super::artifact::process_image_path;
use super::io::StderrDrain;
use super::{observe_exit, try_observe_exit, wait_until};
use crate::process::SpawnTimingReceipt;
use crate::process::capacity::TreeCapacityLease;
use crate::process::graceful_exit::settle_output_before;
use crate::process::supervisor::{TerminationRecord, TreeExit, ZeroProcessToken};
use sage_process::{error::LaunchError, handle::NativeHandle, job::JobBoundary};

mod grace;
#[cfg(any(debug_assertions, feature = "diagnostics", feature = "fixture"))]
mod identity;

pub struct RunningTree {
    stdin: super::io::StdinEndpoint,
    stdout: super::io::StdoutEndpoint,
    control: TreeControl,
}

impl RunningTree {
    pub fn into_parts(
        self,
    ) -> (
        super::io::StdinEndpoint,
        super::io::StdoutEndpoint,
        TreeControl,
    ) {
        (self.stdin, self.stdout, self.control)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn control_for_test(&self) -> TreeControl {
        self.control.clone()
    }

    pub(super) fn new(
        stdin: super::io::StdinEndpoint,
        stdout: super::io::StdoutEndpoint,
        authority: TreeAuthority,
    ) -> Self {
        Self {
            stdin,
            stdout,
            control: TreeControl(Arc::new(authority)),
        }
    }
}

#[derive(Clone)]
pub struct TreeControl(Arc<TreeAuthority>);

impl TreeControl {
    pub fn log_wait_handle_observation(&self, checkpoint: &'static str) {
        match self.wait_handle_observation() {
            Ok(observation) => tracing::info!(
                checkpoint,
                wait_handle_pid = observation.process_id,
                wait_handle_image = ?observation.image,
                job_active_processes = observation.job_active_processes,
                job_total_processes = observation.job_total_processes,
                "ACP wait handle and job membership observed"
            ),
            Err(error) => tracing::warn!(checkpoint, ?error, "ACP wait-handle observation failed"),
        }
    }

    fn wait_handle_observation(&self) -> Result<WaitHandleObservation, LaunchError> {
        let process = self.0.process.raw();
        // SAFETY: the supervisor retains the live root process handle for the call.
        let process_id = unsafe { GetProcessId(process) };
        if process_id == 0 {
            return Err(LaunchError::ContainmentFailure);
        }
        Ok(WaitHandleObservation {
            process_id,
            image: process_image_path(process)?,
            job_active_processes: self.0.job.active_processes(self.0.accounting_capacity())?,
            job_total_processes: self.0.job.total_processes()?,
        })
    }

    #[cfg(any(test, feature = "fixture"))]
    pub fn spawn_timing_receipt(&self) -> SpawnTimingReceipt {
        self.0.spawn_timing
    }

    #[cfg(feature = "fixture")]
    pub fn set_characterization_observation(
        &self,
        observation: crate::characterization_observation::CharacterizationObservation,
    ) -> Result<(), LaunchError> {
        if *locked(&self.0.convergence)? {
            return Err(LaunchError::ContainmentFailure);
        }
        let mut state = locked(&self.0.characterization_observation)?;
        if state.job_zero_observed || state.sink.is_some() {
            return Err(LaunchError::ContainmentFailure);
        }
        state.sink = Some(observation);
        Ok(())
    }

    /// Dispatches termination without touching stdin/stdout or waiting for a
    /// blocked reader. Completion is observed separately through `wait`.
    pub fn request_termination(&self, reason: TreeExit) -> Result<(), LaunchError> {
        {
            locked(&self.0.termination)?.request_now(reason, || self.native_exit_if_exited());
        }
        self.0.job.terminate()
    }

    /// The root's own exit status when it ended before Sage first requested
    /// termination; `None` while it runs or once Sage ended it.
    pub fn exit_before_termination(&self) -> Result<Option<TreeExit>, LaunchError> {
        Ok(locked(&self.0.termination)?.exit_before_request(|| self.native_exit_if_exited()))
    }

    pub fn stderr_watermark(&self) -> Option<u64> {
        self.0.stderr.watermark().ok()
    }

    /// The harness's JSON-RPC stderr error written at or after `watermark`,
    /// read once the drain settles or `deadline` passes.
    pub fn harness_error(&self, deadline: Instant, watermark: u64) -> Option<String> {
        let _ = self.0.stderr.wait_until(deadline);
        let diagnostic = self.0.stderr.diagnostic_since(watermark).ok()?;
        diagnostic.json_rpc_error_message().map(str::to_owned)
    }

    fn native_exit_if_exited(&self) -> Option<TreeExit> {
        let code = self.native_exit_code_if_exited().ok().flatten()?;
        Some(TreeExit::Exited { code: Some(code) })
    }

    pub fn wait_root_exit(&self) -> Result<TreeExit, LaunchError> {
        self.wait_root_exit_until(self.native_wait_deadline()?)
    }

    pub fn observe_root_exit(&self) -> Result<TreeExit, LaunchError> {
        observe_exit(self.0.process.raw())?;
        self.observed_exit()
    }

    fn wait_root_exit_until(&self, deadline: Instant) -> Result<TreeExit, LaunchError> {
        self.finish_grace(deadline)?;
        wait_until(self.0.process.raw(), deadline)?;
        self.observed_exit()
    }

    fn observed_exit(&self) -> Result<TreeExit, LaunchError> {
        let code = self.native_exit_code()?;
        let requested = locked(&self.0.termination)?.requested();
        Ok(requested.unwrap_or(TreeExit::Exited { code: Some(code) }))
    }

    #[cfg(test)]
    pub fn wait(&self) -> Result<TreeExit, LaunchError> {
        self.wait_until(self.native_wait_deadline()?)
    }

    #[cfg(feature = "fixture")]
    pub fn wait_before(&self, deadline: Instant) -> Result<TreeExit, LaunchError> {
        self.wait_until(deadline)
    }

    pub fn wait_zero(&self) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        let exit = self.wait_until(self.native_wait_deadline()?)?;
        Ok((exit, ZeroProcessToken::new(self.0.runtime_epoch)))
    }

    pub fn wait_zero_before(
        &self,
        deadline: Instant,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        let native_deadline = self.native_wait_deadline()?;
        let exit = self.wait_until(deadline.min(native_deadline))?;
        Ok((exit, ZeroProcessToken::new(self.0.runtime_epoch)))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn wait_zero_within(
        &self,
        timeout: Duration,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        let exit = self.wait_until(Instant::now() + timeout.min(self.0.terminate_deadline))?;
        Ok((exit, ZeroProcessToken::new(self.0.runtime_epoch)))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn terminate_zero(
        &self,
        reason: TreeExit,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        let deadline = Instant::now() + self.0.terminate_deadline;
        self.terminate_zero_before(reason, deadline)
    }

    pub fn terminate_zero_before(
        &self,
        reason: TreeExit,
        deadline: Instant,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        let deadline = deadline.min(Instant::now() + self.0.terminate_deadline);
        self.request_termination(reason)?;
        let exit = self.wait_until(deadline)?;
        Ok((exit, ZeroProcessToken::new(self.0.runtime_epoch)))
    }

    pub fn stderr_summary(&self) -> Result<SafeDiagnostic, LaunchError> {
        self.0.stderr.summary()
    }

    pub fn stderr_diagnostic(&self) -> Result<SafeStderrDiagnostic, LaunchError> {
        self.0.stderr.diagnostic()
    }

    /// Captures an already-observed native exit before any Sage-requested
    /// termination can replace its diagnostic classification.
    pub fn native_exit_code_if_exited(&self) -> Result<Option<i32>, LaunchError> {
        if !try_observe_exit(self.0.process.raw())? {
            return Ok(None);
        }
        self.native_exit_code().map(Some)
    }

    fn wait_until(&self, deadline: Instant) -> Result<TreeExit, LaunchError> {
        let exit = self.wait_root_exit_until(deadline)?;
        self.0.converge_until(deadline)?;
        Ok(exit)
    }

    fn native_exit_code(&self) -> Result<i32, LaunchError> {
        let mut code = 0_u32;
        // SAFETY: the retained process handle is live and code is writable.
        if unsafe { GetExitCodeProcess(self.0.process.raw(), &mut code) } == 0 {
            return Err(LaunchError::ContainmentFailure);
        }
        Ok(code as i32)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn active_processes(&self) -> Result<u32, LaunchError> {
        self.0.job.active_processes(self.0.accounting_capacity())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn total_processes(&self) -> Result<u32, LaunchError> {
        self.0.job.total_processes()
    }

    #[cfg(test)]
    pub(super) fn settled_root_and_stderr_membership_snapshot(&self) -> (u32, u32) {
        assert_eq!(try_observe_exit(self.0.process.raw()), Ok(true));
        assert_eq!(self.0.stderr.wait_until(Instant::now()), Ok(()));
        super::descendant_settlement_tests::membership_snapshot(self.0.job.raw())
    }

    #[cfg(test)]
    pub(super) fn contains_exact_handle(
        &self,
        process: windows_sys::Win32::Foundation::HANDLE,
    ) -> bool {
        let mut member = 0;
        assert_ne!(
            // SAFETY: both handles are retained by the diagnostic test and supervisor.
            unsafe {
                windows_sys::Win32::System::JobObjects::IsProcessInJob(
                    process,
                    self.0.job.raw(),
                    &mut member,
                )
            },
            0
        );
        member != 0
    }
}

fn locked<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, LaunchError> {
    mutex.lock().map_err(|_| LaunchError::ContainmentFailure)
}

#[derive(Debug)]
pub(super) struct WaitHandleObservation {
    pub process_id: u32,
    pub image: std::path::PathBuf,
    pub job_active_processes: u32,
    pub job_total_processes: u32,
}

pub(super) struct TreeAuthority {
    pub(super) process: NativeHandle,
    pub(super) thread: NativeHandle,
    pub(super) job: JobBoundary,
    pub(super) artifact: VerifiedArtifact,
    pub(super) stderr: StderrDrain,
    pub(super) lease: Mutex<Option<TreeCapacityLease>>,
    pub(super) active_process_limit: u32,
    pub(super) terminate_deadline: Duration,
    pub(super) absolute_cleanup_deadline: Option<Instant>,
    pub(super) termination: Mutex<TerminationRecord>,
    pub(super) convergence: Mutex<bool>,
    #[cfg(feature = "fixture")]
    pub(super) characterization_observation: Mutex<CharacterizationObservationState>,
    pub(super) runtime_epoch: u64,
    #[cfg(any(debug_assertions, feature = "diagnostics", feature = "fixture"))]
    pub(super) identity_receipt: OnceLock<crate::process::ProcessIdentityReceipt>,
    #[cfg_attr(
        not(any(test, feature = "fixture")),
        expect(
            dead_code,
            reason = "only the fixture characterization reads spawn timing"
        )
    )]
    pub(super) spawn_timing: SpawnTimingReceipt,
}

#[cfg(feature = "fixture")]
#[derive(Default)]
pub(super) struct CharacterizationObservationState {
    sink: Option<crate::characterization_observation::CharacterizationObservation>,
    job_zero_observed: bool,
}

impl TreeAuthority {
    fn accounting_capacity(&self) -> u32 {
        self.active_process_limit
            .saturating_add(super::CONSOLE_HOST_PROCESSES)
    }

    pub(super) fn converge_until(&self, deadline: Instant) -> Result<(), LaunchError> {
        let mut converged = locked(&self.convergence)?;
        if *converged {
            return Ok(());
        }
        wait_until(self.process.raw(), deadline)?;
        let capacity = self.accounting_capacity();
        if self.job.active_processes(capacity)? != 0 {
            self.job.terminate()?;
        }
        self.job.wait_for_zero(capacity, deadline)?;
        #[cfg(feature = "fixture")]
        {
            let observation = {
                let mut state = locked(&self.characterization_observation)?;
                if state.job_zero_observed {
                    None
                } else {
                    state.job_zero_observed = true;
                    state.sink.clone()
                }
            };
            if let Some(observation) = observation {
                observation.record(
                    crate::characterization_observation::CharacterizationObservationEvent::JobZero,
                );
            }
        }
        settle_output_before(deadline, |settled| self.stderr.wait_until(settled))?;
        let lease = locked(&self.lease)?
            .take()
            .ok_or(LaunchError::ContainmentFailure)?;
        lease.release_after_zero()?;
        *converged = true;
        Ok(())
    }

    fn shutdown(&self) -> Result<(), LaunchError> {
        let native_deadline = Instant::now() + self.terminate_deadline;
        let deadline = self
            .absolute_cleanup_deadline
            .map_or(native_deadline, |absolute| native_deadline.min(absolute));
        if *locked(&self.convergence)? {
            return Ok(());
        }
        {
            locked(&self.termination)?.request_now(TreeExit::ParentShutdown, || None);
        }
        self.job.terminate()?;
        self.converge_until(deadline)
    }
}

impl Drop for TreeAuthority {
    fn drop(&mut self) {
        let _ = self.shutdown();
        // Retain native handles and the verified executable until convergence.
        let _ = self.thread.raw();
        let _ = self.artifact.file.metadata();
    }
}
