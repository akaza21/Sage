use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::acp::process::{TreeControl, TreeExit, ZeroProcessToken};
use crate::acp::redaction::{SafeDiagnostic, SafeStderrDiagnostic};
use sage_process::error::LaunchError;

use super::ProcessTreeControl;

/// Process-tree control operations required by `LiveRunnerHandle`, activation
/// handoff, and runner shutdown. Both direct `TreeControl` and shared-host
/// lease controls implement this trait cleanly.
pub(crate) trait RunnerProcessControl:
    ProcessTreeControl<ZeroProof = ZeroProcessToken> + Send + Sync
{
    fn wait_zero_before(
        &self,
        deadline: Instant,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError>;
    fn terminate_zero_before(
        &self,
        reason: TreeExit,
        deadline: Instant,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError>;
    fn stderr_summary(&self) -> Result<SafeDiagnostic, LaunchError>;
    fn stderr_diagnostic(&self) -> Result<SafeStderrDiagnostic, LaunchError>;
    fn native_exit_code_if_exited(&self) -> Result<Option<i32>, LaunchError>;
    fn exit_before_termination(&self) -> Result<Option<TreeExit>, LaunchError>;
    fn request_graceful_termination_with_grace(
        &self,
        reason: TreeExit,
        grace: Duration,
    ) -> Result<(), LaunchError>;
    fn real_tree_control(&self) -> Option<TreeControl> {
        None
    }
}

impl RunnerProcessControl for TreeControl {
    fn wait_zero_before(
        &self,
        deadline: Instant,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        TreeControl::wait_zero_before(self, deadline)
    }

    fn terminate_zero_before(
        &self,
        reason: TreeExit,
        deadline: Instant,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        TreeControl::terminate_zero_before(self, reason, deadline)
    }

    fn stderr_summary(&self) -> Result<SafeDiagnostic, LaunchError> {
        TreeControl::stderr_summary(self)
    }

    fn stderr_diagnostic(&self) -> Result<SafeStderrDiagnostic, LaunchError> {
        TreeControl::stderr_diagnostic(self)
    }

    fn native_exit_code_if_exited(&self) -> Result<Option<i32>, LaunchError> {
        TreeControl::native_exit_code_if_exited(self)
    }

    fn exit_before_termination(&self) -> Result<Option<TreeExit>, LaunchError> {
        TreeControl::exit_before_termination(self)
    }

    fn request_graceful_termination_with_grace(
        &self,
        reason: TreeExit,
        grace: Duration,
    ) -> Result<(), LaunchError> {
        TreeControl::request_graceful_termination(self, reason, grace)
    }

    fn real_tree_control(&self) -> Option<TreeControl> {
        Some(self.clone())
    }
}

/// Shared trait-object handle for either a dedicated `TreeControl` or a
/// shared-host Codex lease control.
#[derive(Clone)]
pub(crate) struct RunnerControl(Arc<dyn RunnerProcessControl>);

impl RunnerControl {
    pub(crate) fn new(control: impl RunnerProcessControl + 'static) -> Self {
        Self(Arc::new(control))
    }

    pub(crate) fn request_termination(&self, reason: TreeExit) -> Result<(), LaunchError> {
        self.0.request_termination(reason)
    }

    pub(crate) fn terminate_zero_before(
        &self,
        reason: TreeExit,
        deadline: Instant,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        self.0.terminate_zero_before(reason, deadline)
    }
}

impl From<TreeControl> for RunnerControl {
    fn from(control: TreeControl) -> Self {
        Self::new(control)
    }
}

impl ProcessTreeControl for RunnerControl {
    type ZeroProof = ZeroProcessToken;

    fn request_termination(&self, reason: TreeExit) -> Result<(), LaunchError> {
        self.0.request_termination(reason)
    }

    fn request_graceful_termination(&self, reason: TreeExit) -> Result<(), LaunchError> {
        self.0.request_graceful_termination(reason)
    }

    fn wait_root_exit(&self) -> Result<TreeExit, LaunchError> {
        self.0.wait_root_exit()
    }

    fn log_wait_handle_observation(&self, checkpoint: &'static str) {
        self.0.log_wait_handle_observation(checkpoint);
    }

    fn observe_root_exit(&self) -> Result<TreeExit, LaunchError> {
        self.0.observe_root_exit()
    }

    fn wait_zero(&self) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        self.0.wait_zero()
    }

    fn stderr_watermark(&self) -> Option<u64> {
        self.0.stderr_watermark()
    }

    fn harness_error(&self, deadline: Instant, watermark: u64) -> Option<String> {
        self.0.harness_error(deadline, watermark)
    }
}

impl RunnerProcessControl for RunnerControl {
    fn wait_zero_before(
        &self,
        deadline: Instant,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        self.0.wait_zero_before(deadline)
    }

    fn terminate_zero_before(
        &self,
        reason: TreeExit,
        deadline: Instant,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        self.0.terminate_zero_before(reason, deadline)
    }

    fn stderr_summary(&self) -> Result<SafeDiagnostic, LaunchError> {
        self.0.stderr_summary()
    }

    fn stderr_diagnostic(&self) -> Result<SafeStderrDiagnostic, LaunchError> {
        self.0.stderr_diagnostic()
    }

    fn native_exit_code_if_exited(&self) -> Result<Option<i32>, LaunchError> {
        self.0.native_exit_code_if_exited()
    }

    fn exit_before_termination(&self) -> Result<Option<TreeExit>, LaunchError> {
        self.0.exit_before_termination()
    }

    fn request_graceful_termination_with_grace(
        &self,
        reason: TreeExit,
        grace: Duration,
    ) -> Result<(), LaunchError> {
        self.0
            .request_graceful_termination_with_grace(reason, grace)
    }

    fn real_tree_control(&self) -> Option<TreeControl> {
        self.0.real_tree_control()
    }
}
