use std::time::Instant;

use sage_acp_core::{
    LaunchSpec, PlatformSupervisor, StdinEndpoint, StdoutEndpoint, TreeControl, TreeExit,
};
use sage_acp_runtime::{RunnerControl, RunnerProcessControl, SessionTreeLease};
use sage_acp_store::ActivateSessionCommand;

use super::super::{
    cleanup::Starting,
    helpers::{after_launch, map_gate_error, recovery_required},
    types::{AbortedStart, ActivationAbortIntent, PendingCodexRecovery, Stopped},
};
use super::{
    CodexSharedHostPool,
    lease::LeasePipes,
    transport::{CodexStdin, CodexStdout},
};
use crate::service::{
    CodexLaunchSetupError, CodexSessionError,
    codex_operation::{ActiveCodexOperation, OperationClass, PreparedCodexOperation},
    live_lanes::Lane,
};

pub(in super::super) struct AcquiredCodexPipes {
    pub(in super::super) starting: Starting,
    pub(in super::super) session_lease: SessionTreeLease,
    pub(in super::super) stdin: CodexStdin,
    pub(in super::super) stdout: CodexStdout,
    pub(in super::super) active: ActiveCodexOperation,
    pub(in super::super) operation_deadline: Instant,
}

enum AgentProcess {
    Shared(LeasePipes),
    Own(StdinEndpoint, StdoutEndpoint, TreeControl),
}

impl AgentProcess {
    fn control(&self) -> RunnerControl {
        match self {
            Self::Shared(pipes) => RunnerControl::new(pipes.control.clone()),
            Self::Own(_, _, control) => control.clone().into(),
        }
    }

    fn into_pipes(self) -> (CodexStdin, CodexStdout) {
        match self {
            Self::Shared(LeasePipes { stdin, stdout, .. }) => {
                (CodexStdin(Box::new(stdin)), CodexStdout(Box::new(stdout)))
            }
            Self::Own(stdin, stdout, _) => {
                (CodexStdin(Box::new(stdin)), CodexStdout(Box::new(stdout)))
            }
        }
    }
}

impl Lane<'_> {
    pub(in super::super) async fn acquire_codex_pipes(
        &self,
        abort: ActivationAbortIntent,
        command: ActivateSessionCommand,
        spec: &LaunchSpec,
        mut deadlines: (Instant, Instant),
    ) -> Result<AcquiredCodexPipes, CodexSessionError> {
        let owner = &abort.owner;
        let digest = &abort.binding_digest;
        let lease_epoch = owner.runtime_epoch.get();
        let abandon = |error| {
            let _ = self.runtime.abandon_start(owner);
            error
        };
        let gate_prepared = self
            .codex_gate
            .prepare(OperationClass::Live)
            .map_err(|error| abandon(map_gate_error(error)))?;
        let hosts = &self.codex_shared_hosts;
        let shared = hosts.try_acquire_existing(digest, spec, lease_epoch);
        let process = match shared {
            Some(pipes) => Ok(pipes),
            None => Err(self
                .live_trees
                .try_acquire(spec.limits.descendants)
                .map_err(|_| abandon(CodexSessionError::Capacity))?),
        };
        let session_lease = match self.sessions.activate_session(command).await {
            Ok(lease) => lease,
            Err(mut failure) => {
                let shared = process.as_ref().ok().map(|pipes| pipes.control.clone());
                let stop_shared = || {
                    if let Some(shared) = shared {
                        let _ = shared.terminate_zero_before(TreeExit::ParentShutdown, deadlines.1);
                    }
                };
                let Some(recovery) = failure.recovery.take() else {
                    stop_shared();
                    return Err(abandon(CodexSessionError::Session(failure.error)));
                };
                match recovery.retry().await {
                    Ok(lease) => lease,
                    Err(mut retry) => {
                        stop_shared();
                        let _ = self.runtime.mark_recovery(owner);
                        if let Some(recovery) = retry.recovery.take() {
                            let recovery = PendingCodexRecovery::Activation(recovery);
                            self.retain_codex_recovery(recovery);
                        }
                        return Err(recovery_required("session activation is unconfirmed"));
                    }
                }
            }
        };
        let process = match process {
            Ok(pipes) => AgentProcess::Shared(pipes),
            Err(process_lease) => {
                let launch_started = Instant::now();
                let tree = match PlatformSupervisor::launch(spec, process_lease) {
                    Ok(tree) => tree,
                    Err(failure) => {
                        tracing::warn!(
                            launch_error = ?failure.error(),
                            runtime_epoch = lease_epoch,
                            "Codex live session process launch failed"
                        );
                        return Err(self
                            .abort_failed_launch(&abort, session_lease, failure)
                            .await);
                    }
                };
                deadlines = after_launch(deadlines, launch_started.elapsed());
                let (stdin, stdout, control) = tree.into_parts();
                AgentProcess::Own(stdin, stdout, control)
            }
        };
        let mut starting = Starting {
            control: process.control(),
            cleanup_deadline: deadlines.1,
            abort,
        };
        let active = match self.begin_operation(&gate_prepared, &starting.control) {
            Ok(active) => active,
            Err(setup) => {
                let (mut stdin, _stdout) = process.into_pipes();
                return Err(self
                    .abort_before_driver(&starting, session_lease, &mut stdin, setup)
                    .await);
            }
        };
        let process = match process {
            AgentProcess::Own(stdin, stdout, control) if CodexSharedHostPool::can_share(spec) => {
                let digest = &starting.abort.binding_digest;
                let own = (stdin, stdout, control);
                match hosts.launch_first(digest, spec, lease_epoch, own, deadlines) {
                    Ok(pipes) => AgentProcess::Shared(pipes),
                    Err(token) => {
                        return Err(self.abort_shared_launch(starting.abort, session_lease, token));
                    }
                }
            }
            process => process,
        };
        starting.control = process.control();
        let (stdin, stdout) = process.into_pipes();
        Ok(AcquiredCodexPipes {
            starting,
            session_lease,
            stdin,
            stdout,
            active,
            operation_deadline: deadlines.0,
        })
    }

    fn begin_operation(
        &self,
        prepared: &PreparedCodexOperation,
        control: &RunnerControl,
    ) -> Result<ActiveCodexOperation, CodexLaunchSetupError> {
        let active = self
            .codex_gate
            .begin(prepared)
            .map_err(|_| CodexLaunchSetupError::ActiveOperation)?;
        active
            .register_control(control.clone())
            .map_err(|_| CodexLaunchSetupError::ControlRegistration)?;
        Ok(active)
    }

    fn abort_shared_launch(
        &self,
        abort: ActivationAbortIntent,
        lease: SessionTreeLease,
        stopped: Option<sage_acp_core::ZeroProcessToken>,
    ) -> CodexSessionError {
        let Some(token) = stopped else {
            let _ = self.runtime.mark_recovery(&abort.owner);
            return recovery_required("shared agent left processes");
        };
        let start = AbortedStart { abort, lease };
        match self.settle_start(start, Stopped::Token(token)) {
            None => CodexSessionError::LaunchSetup(CodexLaunchSetupError::Mailbox),
            Some(left) => {
                self.retain_codex_recovery(left);
                recovery_required("shared agent abort is unrecorded")
            }
        }
    }
}
