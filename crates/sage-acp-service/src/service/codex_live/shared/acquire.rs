use std::time::Instant;

use sage_acp_core::{LaunchSpec, PlatformSupervisor, TreeExit};
use sage_acp_runtime::{RunnerControl, RunnerProcessControl, SessionTreeLease};
use sage_acp_store::ActivateSessionCommand;

use super::super::super::{
    CodexLaunchSetupError, CodexSessionError,
    codex_operation::{ActiveCodexOperation, OperationClass, PreparedCodexOperation},
    live_lanes::Lane,
};
use super::super::{
    helpers::{after_launch, map_gate_error, recovery_required},
    types::{AbortedStart, ActivationAbortIntent, PendingCodexRecovery},
};
use super::{CodexSharedHostPool, CodexStdin, CodexStdout, lease::LeasePipes};

pub(crate) struct AcquiredCodexPipes {
    pub(in super::super) session_lease: SessionTreeLease,
    pub(in super::super) stdin: CodexStdin,
    pub(in super::super) stdout: CodexStdout,
    pub(in super::super) control: RunnerControl,
    pub(in super::super) active: ActiveCodexOperation,
    pub(in super::super) operation_deadline: Instant,
    pub(in super::super) cleanup_deadline: Instant,
}

impl Lane<'_> {
    pub(in super::super) async fn acquire_codex_pipes(
        &self,
        abort: &ActivationAbortIntent,
        command: ActivateSessionCommand,
        spec: &LaunchSpec,
        deadlines: (Instant, Instant),
    ) -> Result<AcquiredCodexPipes, CodexSessionError> {
        let gate_prepared = match self.codex_gate.prepare(OperationClass::Live) {
            Ok(gate) => gate,
            Err(error) => {
                let _ = self.runtime.abandon_start(&abort.owner);
                return Err(map_gate_error(error));
            }
        };
        let lease_epoch = abort.owner.runtime_epoch.get();
        let shared =
            self.codex_shared_hosts
                .try_acquire_existing(&abort.binding_digest, spec, lease_epoch);
        let process = match shared {
            Some(pipes) => Ok(pipes),
            None => Err(self
                .live_trees
                .try_acquire(spec.limits.descendants)
                .map_err(|_| {
                    let _ = self.runtime.abandon_start(&abort.owner);
                    CodexSessionError::Capacity
                })?),
        };
        let session_lease = match self.sessions.activate_session(command).await {
            Ok(lease) => lease,
            Err(mut failure) => {
                let Some(recovery) = failure.recovery.take() else {
                    stop_shared(process, deadlines.1);
                    let _ = self.runtime.abandon_start(&abort.owner);
                    return Err(CodexSessionError::Session(failure.error));
                };
                match recovery.retry().await {
                    Ok(lease) => lease,
                    Err(mut retry) => {
                        stop_shared(process, deadlines.1);
                        let _ = self.runtime.mark_recovery(&abort.owner);
                        if let Some(recovery) = retry.recovery.take() {
                            self.retain_codex_recovery(PendingCodexRecovery::Activation {
                                recovery,
                            });
                        }
                        return Err(recovery_required("session activation is unconfirmed"));
                    }
                }
            }
        };
        let mut deadlines = deadlines;
        let (mut stdin, stdout, control, launched) = match process {
            Ok(pipes) => (
                CodexStdin::Shared(pipes.stdin),
                CodexStdout::Shared(pipes.stdout),
                RunnerControl::new(pipes.control),
                None,
            ),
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
                            .abort_failed_launch(abort, session_lease, failure)
                            .await);
                    }
                };
                deadlines = after_launch(deadlines, launch_started.elapsed());
                let (stdin, stdout, control) = tree.into_parts();
                (
                    CodexStdin::Direct(stdin),
                    CodexStdout::Direct(stdout),
                    RunnerControl::from(control.clone()),
                    Some(control),
                )
            }
        };
        let (session_lease, active) = self
            .begin_active_operation(
                gate_prepared,
                abort,
                session_lease,
                &mut stdin,
                &control,
                deadlines.1,
            )
            .await?;
        let acquired = |stdin, stdout, control, session_lease, active| AcquiredCodexPipes {
            session_lease,
            stdin,
            stdout,
            control,
            active,
            operation_deadline: deadlines.0,
            cleanup_deadline: deadlines.1,
        };
        let raw = match (stdin, stdout, launched) {
            (CodexStdin::Direct(stdin), CodexStdout::Direct(stdout), Some(control))
                if CodexSharedHostPool::can_share(spec) =>
            {
                (stdin, stdout, control)
            }
            (stdin, stdout, _) => {
                return Ok(acquired(stdin, stdout, control, session_lease, active));
            }
        };
        match self.codex_shared_hosts.launch_first(
            &abort.binding_digest,
            spec,
            lease_epoch,
            raw,
            deadlines,
        ) {
            Ok((pipes, _poolable)) => Ok(acquired(
                CodexStdin::Shared(pipes.stdin),
                CodexStdout::Shared(pipes.stdout),
                RunnerControl::new(pipes.control),
                session_lease,
                active,
            )),
            Err(Some(token)) => {
                drop(active);
                if let Err(pending) = self.shutdown_activation_after_token(
                    AbortedStart {
                        abort: abort.clone(),
                        lease: session_lease,
                    },
                    token,
                ) {
                    self.retain_codex_recovery(pending);
                    return Err(recovery_required("shared agent abort is unrecorded"));
                }
                Err(CodexSessionError::LaunchSetup(
                    CodexLaunchSetupError::Mailbox,
                ))
            }
            Err(None) => {
                drop(active);
                let _ = self.runtime.mark_recovery(&abort.owner);
                Err(recovery_required("shared agent left processes"))
            }
        }
    }

    async fn begin_active_operation(
        &self,
        gate_prepared: PreparedCodexOperation,
        abort: &ActivationAbortIntent,
        session_lease: SessionTreeLease,
        stdin: &mut CodexStdin,
        control: &RunnerControl,
        cleanup_deadline: Instant,
    ) -> Result<(SessionTreeLease, ActiveCodexOperation), CodexSessionError> {
        let begun = match self.codex_gate.begin(&gate_prepared) {
            Err(_) => Err((CodexLaunchSetupError::ActiveOperation, None)),
            Ok(active) if active.register_control(control.clone()).is_err() => {
                Err((CodexLaunchSetupError::ControlRegistration, Some(active)))
            }
            Ok(active) => Ok(active),
        };
        let active = match begun {
            Ok(active) => active,
            Err((setup, active)) => {
                return Err(self
                    .abort_pre_runner(
                        abort,
                        session_lease,
                        stdin,
                        control,
                        cleanup_deadline,
                        setup,
                        active,
                    )
                    .await);
            }
        };
        Ok((session_lease, active))
    }
}

fn stop_shared<L>(process: Result<LeasePipes, L>, deadline: Instant) {
    if let Ok(pipes) = process {
        let _ = pipes
            .control
            .terminate_zero_before(TreeExit::ParentShutdown, deadline);
    }
}
