use std::{path::PathBuf, time::Instant};

use windows_sys::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{
        GetExitCodeProcess, GetProcessId, INFINITE, ResumeThread, TerminateProcess,
        WaitForSingleObject,
    },
};

use super::artifact::{VerifiedArtifact, process_image_path};
use crate::process::supervisor::{LaunchSpec, TreeExit};
use sage_process::{error::LaunchError, handle::NativeHandle, job::JobBoundary};

const CONSOLE_HOST_PROCESSES: u32 = 1;

pub(in crate::process) struct NativeTree {
    process: NativeHandle,
    thread: Result<NativeHandle, LaunchError>,
    pub(super) job: JobBoundary,
    artifact: Option<VerifiedArtifact>,
    image: PathBuf,
    capacity: u32,
    contained: bool,
    #[cfg(any(debug_assertions, feature = "diagnostics"))]
    identity: std::sync::OnceLock<crate::process::ProcessIdentityReceipt>,
}

impl NativeTree {
    pub(super) fn suspended(
        (process, thread): (NativeHandle, Result<NativeHandle, LaunchError>),
        job: JobBoundary,
        artifact: VerifiedArtifact,
        image: PathBuf,
        spec: &LaunchSpec,
    ) -> Self {
        Self {
            process,
            thread,
            job,
            artifact: Some(artifact),
            image,
            capacity: spec
                .limits
                .active_processes
                .saturating_add(CONSOLE_HOST_PROCESSES),
            contained: false,
            #[cfg(any(debug_assertions, feature = "diagnostics"))]
            identity: std::sync::OnceLock::new(),
        }
    }

    pub(in crate::process) fn contain(&mut self, spec: &LaunchSpec) -> Result<(), LaunchError> {
        // SAFETY: `process` is this tree's own live handle.
        unsafe { self.job.assign(self.process.raw()) }?;
        self.contained = true;
        let artifact = self
            .artifact
            .take()
            .ok_or(LaunchError::ContainmentFailure)?;
        artifact.matches_running_image(self.process.raw(), spec, &self.image)
    }

    pub(in crate::process) fn resume(&self) -> Result<(), LaunchError> {
        let thread = self.thread.as_ref().map_err(|error| *error)?;
        // SAFETY: the retained primary thread was created suspended.
        if unsafe { ResumeThread(thread.raw()) } == u32::MAX {
            return Err(LaunchError::ContainmentFailure);
        }
        Ok(())
    }

    pub(in crate::process) fn log_observation(&self, checkpoint: &'static str) {
        let observe = || {
            // SAFETY: the supervisor retains the live root process handle for the call.
            let process_id = unsafe { GetProcessId(self.process.raw()) };
            if process_id == 0 {
                return Err(LaunchError::ContainmentFailure);
            }
            Ok((
                process_id,
                process_image_path(self.process.raw())?,
                self.job.active_processes(self.capacity)?,
                self.job.total_processes()?,
            ))
        };
        match observe() {
            Ok((process_id, image, active, total)) => tracing::info!(
                checkpoint,
                wait_handle_pid = process_id,
                wait_handle_image = ?image,
                job_active_processes = active,
                job_total_processes = total,
                "ACP wait handle and job membership observed"
            ),
            Err(error) => tracing::warn!(checkpoint, ?error, "ACP wait-handle observation failed"),
        }
    }

    #[cfg(any(debug_assertions, feature = "diagnostics"))]
    pub(in crate::process) fn identity_receipt(
        &self,
        runtime_epoch: u64,
    ) -> Result<crate::process::ProcessIdentityReceipt, LaunchError> {
        if let Some(known) = self.identity.get() {
            return Ok(known.clone());
        }
        let receipt = super::identity::observe(self.process.raw(), runtime_epoch)?;
        Ok(self.identity.get_or_init(|| receipt).clone())
    }

    pub(in crate::process) fn try_exit(&self) -> Result<Option<TreeExit>, LaunchError> {
        match wait(self.process.raw(), 0) {
            Ok(()) => self.exit().map(Some),
            Err(LaunchError::Deadline) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(in crate::process) fn wait_exit(
        &self,
        deadline: Option<Instant>,
    ) -> Result<TreeExit, LaunchError> {
        wait(
            self.process.raw(),
            deadline.map_or(INFINITE, milliseconds_to),
        )?;
        self.exit()
    }

    fn exit(&self) -> Result<TreeExit, LaunchError> {
        let mut code = 0_u32;
        // SAFETY: the retained process handle is live and code is writable.
        if unsafe { GetExitCodeProcess(self.process.raw(), &mut code) } == 0 {
            return Err(LaunchError::ContainmentFailure);
        }
        Ok(TreeExit::Exited {
            code: Some(code as i32),
        })
    }

    pub(in crate::process) fn kill(&self) -> Result<(), LaunchError> {
        self.job.terminate()
    }

    pub(in crate::process) fn settle(&self, deadline: Instant) -> Result<(), LaunchError> {
        wait(self.process.raw(), milliseconds_to(deadline))?;
        if self.job.active_processes(self.capacity)? != 0 {
            self.job.terminate()?;
        }
        self.job.wait_for_zero(self.capacity, deadline)
    }

    /// The root handle is the authority before Job assignment; after it, Job
    /// accounting must reach zero as well. No PID is queried or rediscovered.
    pub(in crate::process) fn reap(&self, deadline: Instant) -> Result<(), LaunchError> {
        converge_exact(
            self.contained,
            || self.job.terminate(),
            || {
                // SAFETY: this is the retained CreateProcessW handle, not a reopened PID.
                let _ = unsafe { TerminateProcess(self.process.raw(), 1) };
                wait(self.process.raw(), milliseconds_to(deadline))
            },
            || self.job.wait_for_zero(self.capacity, deadline),
        )
    }
}

pub(super) fn converge_exact(
    contained: bool,
    terminate_job: impl FnOnce() -> Result<(), LaunchError>,
    terminate_root: impl FnOnce() -> Result<(), LaunchError>,
    wait_for_zero: impl FnOnce() -> Result<(), LaunchError>,
) -> Result<(), LaunchError> {
    if !contained {
        return terminate_root();
    }
    let job_terminated = terminate_job();
    terminate_root()?;
    wait_for_zero()?;
    job_terminated
}

fn milliseconds_to(deadline: Instant) -> u32 {
    let left = deadline.saturating_duration_since(Instant::now());
    u32::try_from(left.as_millis()).unwrap_or(INFINITE - 1)
}

fn wait(process: HANDLE, milliseconds: u32) -> Result<(), LaunchError> {
    // SAFETY: callers pass the handle their tree keeps open for the whole wait.
    match unsafe { WaitForSingleObject(process, milliseconds) } {
        WAIT_OBJECT_0 => Ok(()),
        WAIT_TIMEOUT => Err(LaunchError::Deadline),
        _ => Err(LaunchError::ContainmentFailure),
    }
}
