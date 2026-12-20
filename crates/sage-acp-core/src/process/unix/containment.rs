use std::{
    process::Child,
    sync::{Arc, Mutex},
    time::Duration,
};

#[cfg(any(debug_assertions, feature = "diagnostics"))]
use crate::process::ProcessIdentityReceipt;
use crate::{
    process::TreeCapacityLease,
    redaction::{SafeDiagnostic, SafeStderrDiagnostic, StderrRing},
};
use sage_process::{error::LaunchError, process_group::ProcessGroup};

use super::{
    super::supervisor::{TerminationRecord, TreeExit},
    spawn::ArtifactIdentity,
};

#[derive(Clone)]
pub struct TreeControl(pub(super) Arc<TreeAuthority>);

pub(super) struct TreeAuthority {
    pub(super) child: Mutex<Child>,
    pub(super) group: Option<ProcessGroup>,
    pub(super) termination: Mutex<TerminationRecord>,
    pub(super) lease: Mutex<Option<TreeCapacityLease>>,
    pub(super) stderr: Arc<Mutex<StderrRing>>,
    pub(super) stderr_done: Mutex<super::reap::StderrDone>,
    pub(super) converged: Mutex<bool>,
    pub(super) runtime_epoch: u64,
    pub(super) terminate_deadline: Duration,
    #[cfg_attr(
        not(any(debug_assertions, feature = "diagnostics")),
        expect(dead_code, reason = "only diagnostics report the process identity")
    )]
    pub(super) artifact: ArtifactIdentity,
    #[cfg_attr(
        not(any(debug_assertions, feature = "diagnostics")),
        expect(dead_code, reason = "only diagnostics report the process identity")
    )]
    pub(super) spawned_millis: u64,
}

impl TreeControl {
    pub(super) fn new(authority: TreeAuthority) -> Self {
        Self(Arc::new(authority))
    }

    pub fn log_wait_handle_observation(&self, checkpoint: &'static str) {
        tracing::info!(
            checkpoint,
            pid = self.pid(),
            "Unix harness root-process watcher attached"
        );
    }

    #[cfg(any(debug_assertions, feature = "diagnostics"))]
    pub fn process_identity_receipt(&self) -> Result<ProcessIdentityReceipt, LaunchError> {
        Ok(ProcessIdentityReceipt::new(
            self.0.runtime_epoch,
            self.pid(),
            self.0.spawned_millis.saturating_mul(10_000),
            self.0.artifact.sha256,
            self.0.artifact.byte_len,
            self.0.artifact.path.clone(),
        ))
    }

    pub fn request_termination(&self, reason: TreeExit) -> Result<(), LaunchError> {
        // The child lock spans the request so the root cannot be killed
        // between observing its status and recording that request.
        let mut child = self
            .0
            .child
            .lock()
            .map_err(|_| LaunchError::ContainmentFailure);
        let status = child.as_mut().ok().map(|child| child.try_wait());
        self.0
            .termination
            .lock()
            .map_err(|_| LaunchError::ContainmentFailure)?
            .request_now(reason, || match &status {
                Some(Ok(Some(status))) => Some(TreeExit::Exited {
                    code: status.code(),
                }),
                _ => None,
            });
        let mut child = child?;
        let status = status.ok_or(LaunchError::ContainmentFailure)?;
        if status.map_err(|_| LaunchError::Io)?.is_none() {
            let group_killed = self.0.group.is_some_and(|group| group.terminate());
            if !group_killed {
                child.kill().map_err(|_| LaunchError::Io)?;
            } else {
                let _ = child.kill();
            }
        }
        Ok(())
    }

    /// The root's own exit status when it ended before Sage first requested
    /// termination; `None` while it runs or once Sage ended it.
    pub fn exit_before_termination(&self) -> Result<Option<TreeExit>, LaunchError> {
        let mut child = self
            .0
            .child
            .lock()
            .map_err(|_| LaunchError::ContainmentFailure)?;
        let termination = *self
            .0
            .termination
            .lock()
            .map_err(|_| LaunchError::ContainmentFailure)?;
        Ok(termination.exit_before_request(|| {
            child
                .try_wait()
                .ok()
                .flatten()
                .map(|status| TreeExit::Exited {
                    code: status.code(),
                })
        }))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn terminate_zero(
        &self,
        reason: TreeExit,
    ) -> Result<(TreeExit, super::super::ZeroProcessToken), LaunchError> {
        self.terminate_zero_before(
            reason,
            std::time::Instant::now() + self.0.terminate_deadline,
        )
    }

    pub fn stderr_summary(&self) -> Result<SafeDiagnostic, LaunchError> {
        self.0
            .stderr
            .lock()
            .map(|ring| ring.safe_summary())
            .map_err(|_| LaunchError::ContainmentFailure)
    }

    pub fn stderr_diagnostic(&self) -> Result<SafeStderrDiagnostic, LaunchError> {
        self.0
            .stderr
            .lock()
            .map(|ring| ring.safe_diagnostic())
            .map_err(|_| LaunchError::ContainmentFailure)
    }

    pub fn native_exit_code_if_exited(&self) -> Result<Option<i32>, LaunchError> {
        self.0
            .child
            .lock()
            .map_err(|_| LaunchError::ContainmentFailure)?
            .try_wait()
            .map(|status| status.and_then(|value| value.code()))
            .map_err(|_| LaunchError::Io)
    }

    fn pid(&self) -> u32 {
        self.0
            .child
            .lock()
            .map(|child| child.id())
            .unwrap_or_default()
    }

    pub(super) fn requested_exit(&self) -> Option<TreeExit> {
        self.0
            .termination
            .lock()
            .ok()
            .and_then(|termination| termination.requested())
    }
}

impl Drop for TreeAuthority {
    fn drop(&mut self) {
        if let Ok(child) = self.child.get_mut()
            && child.try_wait().ok().flatten().is_none()
        {
            if let Some(group) = self.group {
                let _ = group.terminate();
            }
            let _ = child.kill();
        }
    }
}
