use std::time::Instant;

use sage_acp_core::{LaunchSpec, PlatformSupervisor, TreeCapacityPool, TreeExit};
use sage_acp_runtime::{RunnerControl, RunnerProcessControl, SessionTreeLease};
use sage_acp_store::{ActivateSessionCommand, ActivationAbortCategory};

use super::super::super::{
    CodexLaunchSetupError, CodexSessionError,
    codex_operation::{ActiveCodexOperation, PreparedCodexOperation},
    live_lanes::Lane,
};
use super::super::{
    helpers::{after_launch, map_gate_error, recovery_required},
    types::{ActivationAbortIntent, PendingCodexRecovery},
};
use super::{CodexSharedHostPool, CodexStdin, CodexStdout, transport::RunnerCancellation};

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
        let (operation_deadline, cleanup_deadline) = deadlines;
        let gate_prepared = match self.codex_gate.prepare_live() {
            Ok(gate) => gate,
            Err(error) => {
                let _ = self.runtime.abandon_start(&abort.owner);
                return Err(map_gate_error(error));
            }
        };
        let lease_epoch = abort.owner.runtime_epoch.get();
        let existing =
            self.codex_shared_hosts
                .try_acquire_existing(&abort.binding_digest, spec, lease_epoch);
        let process_lease = if existing.is_none() {
            Some(
                TreeCapacityPool::global()
                    .try_acquire(spec.limits.descendants)
                    .map_err(|_| {
                        let _ = self.runtime.abandon_start(&abort.owner);
                        CodexSessionError::Capacity
                    })?,
            )
        } else {
            None
        };
        let session_lease = match self.sessions.activate_session(command).await {
            Ok(lease) => lease,
            Err(mut failure) => {
                if let Some(recovery) = failure.recovery.take() {
                    match recovery.retry().await {
                        Ok(lease) => lease,
                        Err(mut retry) => {
                            if let Some(pipes) = existing {
                                let _ = pipes.control.terminate_zero_before(
                                    TreeExit::ParentShutdown,
                                    cleanup_deadline,
                                );
                            }
                            let _ = self.runtime.mark_recovery(&abort.owner);
                            if let Some(recovery) = retry.recovery.take() {
                                self.retain_codex_recovery(PendingCodexRecovery::Activation {
                                    recovery,
                                });
                            }
                            return Err(recovery_required("session activation is unconfirmed"));
                        }
                    }
                } else {
                    if let Some(pipes) = existing {
                        let _ = pipes
                            .control
                            .terminate_zero_before(TreeExit::ParentShutdown, cleanup_deadline);
                    }
                    let _ = self.runtime.abandon_start(&abort.owner);
                    return Err(CodexSessionError::Session(failure.error));
                }
            }
        };
        if let Some(pipes) = existing {
            let mut stdin = CodexStdin::Shared(pipes.stdin);
            let stdout = CodexStdout::Shared(pipes.stdout);
            let control = RunnerControl::new(pipes.control);
            let (session_lease, active) = self
                .begin_active_operation(
                    gate_prepared,
                    abort,
                    session_lease,
                    &mut stdin,
                    &control,
                    cleanup_deadline,
                )
                .await?;
            return Ok(AcquiredCodexPipes {
                session_lease,
                stdin,
                stdout,
                control,
                active,
                operation_deadline,
                cleanup_deadline,
            });
        }
        let process_lease = process_lease.expect("checked above when no shared host exists");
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
                    .abort_failed_launch(
                        abort,
                        session_lease,
                        failure,
                        ActivationAbortCategory::LaunchFailure,
                    )
                    .await
                    .unwrap_err());
            }
        };
        let (operation_deadline, cleanup_deadline) = after_launch(
            (operation_deadline, cleanup_deadline),
            launch_started.elapsed(),
        );
        let (raw_stdin, raw_stdout, raw_control) = tree.into_parts();
        if !CodexSharedHostPool::can_share(spec) {
            let mut stdin = CodexStdin::Direct(raw_stdin);
            let control = RunnerControl::from(raw_control);
            let (session_lease, active) = self
                .begin_active_operation(
                    gate_prepared,
                    abort,
                    session_lease,
                    &mut stdin,
                    &control,
                    cleanup_deadline,
                )
                .await?;
            return Ok(AcquiredCodexPipes {
                session_lease,
                stdin,
                stdout: CodexStdout::Direct(raw_stdout),
                control,
                active,
                operation_deadline,
                cleanup_deadline,
            });
        }
        let cancel_control = RunnerControl::from(raw_control.clone());
        let active = match self.codex_gate.begin(&gate_prepared) {
            Ok(active) => active,
            Err(_) => {
                let mut stdin = CodexStdin::Direct(raw_stdin);
                return Err(self
                    .abort_pre_runner(
                        abort,
                        session_lease,
                        &mut stdin,
                        &cancel_control,
                        cleanup_deadline,
                        ActivationAbortCategory::AssemblyFailure,
                        CodexLaunchSetupError::ActiveOperation,
                        None,
                    )
                    .await
                    .unwrap_err());
            }
        };
        if active
            .register_cancellation(RunnerCancellation::arc(cancel_control.clone()))
            .is_err()
        {
            let mut stdin = CodexStdin::Direct(raw_stdin);
            return Err(self
                .abort_pre_runner(
                    abort,
                    session_lease,
                    &mut stdin,
                    &cancel_control,
                    cleanup_deadline,
                    ActivationAbortCategory::AssemblyFailure,
                    CodexLaunchSetupError::ControlRegistration,
                    Some(active),
                )
                .await
                .unwrap_err());
        }
        match self.codex_shared_hosts.launch_first(
            &abort.binding_digest,
            spec,
            lease_epoch,
            (raw_stdin, raw_stdout, raw_control),
            (operation_deadline, cleanup_deadline),
        ) {
            Ok((pipes, _poolable)) => Ok(AcquiredCodexPipes {
                session_lease,
                stdin: CodexStdin::Shared(pipes.stdin),
                stdout: CodexStdout::Shared(pipes.stdout),
                control: RunnerControl::new(pipes.control),
                active,
                operation_deadline,
                cleanup_deadline,
            }),
            Err(Some(token)) => {
                drop(active);
                if let Err(pending) = self.shutdown_activation_after_token(
                    abort.clone(),
                    ActivationAbortCategory::AssemblyFailure,
                    session_lease,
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
        let active = match self.codex_gate.begin(&gate_prepared) {
            Ok(active) => active,
            Err(_) => {
                return Err(self
                    .abort_pre_runner(
                        abort,
                        session_lease,
                        stdin,
                        control,
                        cleanup_deadline,
                        ActivationAbortCategory::AssemblyFailure,
                        CodexLaunchSetupError::ActiveOperation,
                        None,
                    )
                    .await
                    .unwrap_err());
            }
        };
        if active
            .register_cancellation(RunnerCancellation::arc(control.clone()))
            .is_err()
        {
            return Err(self
                .abort_pre_runner(
                    abort,
                    session_lease,
                    stdin,
                    control,
                    cleanup_deadline,
                    ActivationAbortCategory::AssemblyFailure,
                    CodexLaunchSetupError::ControlRegistration,
                    Some(active),
                )
                .await
                .unwrap_err());
        }
        Ok((session_lease, active))
    }
}
