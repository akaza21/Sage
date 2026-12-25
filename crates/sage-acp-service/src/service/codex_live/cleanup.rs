use std::{sync::Arc, time::Instant};

use crate::service::{
    CodexLaunchSetupError, CodexSessionError, codex_operation::ActiveCodexOperation,
    live_lanes::Lane,
};
use sage_acp_core::TreeExit;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::{
    ActivationStartFailure, ActivationZeroProcessHandoff, CoordinatorActivationJournal,
    CoordinatorShutdownHandoff, LiveRunnerHandle, RunnerControl, RuntimeHost, SessionTreeLease,
    ZeroProcessProof,
};
use sage_acp_store::ActivationAbortCategory;

use super::{
    helpers::{map_slot_error, recovery_required},
    shared::CodexStdin,
    types::{ActivationAbortIntent, CodexActivationDriver, CodexProcess, PendingCodexRecovery},
};

impl Lane<'_> {
    #[expect(clippy::result_large_err, reason = "Err returns owned recovery state")]
    pub(super) fn shutdown_journal(
        &self,
        abort: ActivationAbortIntent,
        category: ActivationAbortCategory,
        journal: CoordinatorActivationJournal,
        proof: sage_acp_core::ZeroProcessToken,
    ) -> Result<(), PendingCodexRecovery> {
        match journal.into_shutdown_handoff() {
            CoordinatorShutdownHandoff::Runtime(lease) => {
                drop(lease);
                self.shutdown_runtime_after_token(abort.owner, proof)
            }
            CoordinatorShutdownHandoff::Activation(lease) => {
                self.shutdown_activation_after_token(abort, category, lease, proof)
            }
        }
    }

    pub(super) fn release_startup_host(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
        claimed: bool,
    ) -> Result<(), crate::service::runtime_slot::RuntimeSlotError> {
        if claimed {
            self.runtime.abort_claimed_start(owner, host)
        } else {
            self.runtime.abort_start(owner)
        }
    }

    #[expect(clippy::result_large_err, reason = "Err returns owned recovery state")]
    pub(super) fn release_runtime_slot(
        &self,
        owner: RuntimeOwner,
        proof: ZeroProcessProof,
    ) -> Result<(), PendingCodexRecovery> {
        #[cfg(test)]
        let release = if self
            .codex_runtime_release_fail_always
            .load(std::sync::atomic::Ordering::Acquire)
        {
            Err(super::super::runtime_slot::RuntimeSlotError::Recovery)
        } else {
            self.runtime.recover_after_zero_process_fail_once_for_test(
                &owner,
                &self.codex_runtime_release_fail_once,
            )
        };
        #[cfg(not(test))]
        let release = self.runtime.recover_after_zero_process(&owner);
        release.map_err(|_| PendingCodexRecovery::RuntimeProjection { owner, proof })
    }

    pub(super) async fn abort_failed_launch(
        &self,
        abort: &ActivationAbortIntent,
        session_lease: SessionTreeLease,
        failure: sage_acp_core::LaunchFailure,
    ) -> CodexSessionError {
        let category = ActivationAbortCategory::LaunchFailure;
        let launch_error = failure.error();
        let token = match failure.into_zero_process() {
            Ok(token) => token,
            Err(failure) => {
                let _ = self.runtime.mark_recovery(&abort.owner);
                if let Ok((_, recovery)) = failure.into_recovery() {
                    self.retain_codex_recovery(PendingCodexRecovery::Launch {
                        abort: abort.clone(),
                        category,
                        lease: session_lease,
                        recovery,
                    });
                }
                return recovery_required("failed launch left processes");
            }
        };
        if let Err(error) = self
            .record_abort(abort, category, session_lease, token)
            .await
        {
            return error;
        }
        match self.runtime.abort_start(&abort.owner) {
            Ok(()) => CodexSessionError::LaunchFailure(launch_error),
            Err(error) => map_slot_error(error),
        }
    }

    async fn record_abort(
        &self,
        abort: &ActivationAbortIntent,
        category: ActivationAbortCategory,
        mut lease: SessionTreeLease,
        token: sage_acp_core::ZeroProcessToken,
    ) -> Result<(), CodexSessionError> {
        let abort = abort.clone();
        let owner = abort.owner.clone();
        let Ok(proof) = ZeroProcessProof::from_supervisor(owner.clone(), &token) else {
            let recovery = PendingCodexRecovery::ZeroToken {
                abort,
                category,
                lease,
                token,
            };
            return Err(self.needs_recovery(&owner, recovery, "stopped start's proof is foreign"));
        };
        let aborted = lease
            .abort_activation_after_zero_process_retained(abort.command(category), proof)
            .await;
        aborted.map(drop).map_err(|(_, proof)| {
            let recovery = PendingCodexRecovery::Abort {
                abort,
                category,
                lease,
                proof,
            };
            self.needs_recovery(&owner, recovery, "stopped start could not be recorded")
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "explicit ownership-bearing cleanup inputs"
    )]
    pub(super) async fn abort_pre_runner(
        &self,
        abort: &ActivationAbortIntent,
        session_lease: SessionTreeLease,
        stdin: &mut CodexStdin,
        control: &RunnerControl,
        cleanup_deadline: Instant,
        launch_setup: CodexLaunchSetupError,
        active: Option<ActiveCodexOperation>,
    ) -> CodexSessionError {
        stdin.close();
        match self
            .stop_before_runner(abort, session_lease, control, cleanup_deadline)
            .await
        {
            Ok(()) => {
                settle_cleanup(active);
                launch_setup_error(launch_setup)
            }
            Err(error) => {
                settle_cleanup_err(active);
                error
            }
        }
    }

    async fn stop_before_runner(
        &self,
        abort: &ActivationAbortIntent,
        lease: SessionTreeLease,
        control: &RunnerControl,
        cleanup_deadline: Instant,
    ) -> Result<(), CodexSessionError> {
        let category = ActivationAbortCategory::AssemblyFailure;
        let Ok((_, token)) =
            control.terminate_zero_before(TreeExit::ParentShutdown, cleanup_deadline)
        else {
            let recovery = PendingCodexRecovery::PreRunner {
                abort: abort.clone(),
                category,
                lease,
                control: control.clone(),
            };
            return Err(self.needs_recovery(&abort.owner, recovery, "setup abort left processes"));
        };
        self.record_abort(abort, category, lease, token).await?;
        self.runtime.abort_start(&abort.owner).map_err(|_| {
            let _ = self.runtime.mark_recovery(&abort.owner);
            recovery_required("setup abort kept the runtime slot")
        })
    }

    pub(super) async fn abort_driver_before_runner(
        &self,
        abort: &ActivationAbortIntent,
        mut driver: CodexActivationDriver,
        cleanup_deadline: Instant,
        launch_setup: CodexLaunchSetupError,
        host: Option<(Arc<RuntimeHost>, bool)>,
        active: Option<ActiveCodexOperation>,
    ) -> CodexSessionError {
        let category = ActivationAbortCategory::AssemblyFailure;
        driver.fail_before_runner();
        let handoff = match driver.take_zero_process_handoff_before(cleanup_deadline) {
            Ok(handoff) => handoff,
            Err(failure) => {
                let recovery = PendingCodexRecovery::Driver {
                    abort: abort.clone(),
                    category,
                    driver: failure.driver,
                };
                settle_cleanup_err(active);
                return self.needs_recovery(
                    &abort.owner,
                    recovery,
                    "activation abort left processes",
                );
            }
        };
        self.finish_driver_abort(abort, handoff, category, launch_setup, host, active)
            .await
    }

    async fn finish_driver_abort(
        &self,
        abort: &ActivationAbortIntent,
        handoff: ActivationZeroProcessHandoff<CodexProcess>,
        category: ActivationAbortCategory,
        launch_setup: CodexLaunchSetupError,
        host: Option<(Arc<RuntimeHost>, bool)>,
        active: Option<ActiveCodexOperation>,
    ) -> CodexSessionError {
        match self.release_driver(abort, handoff, category, host).await {
            Ok(()) => {
                settle_cleanup(active);
                launch_setup_error(launch_setup)
            }
            Err(error) => error,
        }
    }

    async fn release_driver(
        &self,
        abort: &ActivationAbortIntent,
        handoff: ActivationZeroProcessHandoff<CodexProcess>,
        category: ActivationAbortCategory,
        host: Option<(Arc<RuntimeHost>, bool)>,
    ) -> Result<(), CodexSessionError> {
        let owner = &abort.owner;
        let (_, journal, _) = handoff.parts.into_parts();
        let lease = match journal.into_teardown_lease() {
            Ok(lease) => lease,
            Err(journal) => {
                let recovery = PendingCodexRecovery::Journal {
                    abort: abort.clone(),
                    category,
                    journal: *journal,
                    proof: handoff.proof,
                    host,
                };
                let reason = "activation journal kept its lease";
                return Err(self.needs_recovery(owner, recovery, reason));
            }
        };
        self.record_abort(abort, category, lease, handoff.proof)
            .await?;
        let Some((host, claimed)) = host else {
            return self.runtime.abort_start(owner).map_err(map_slot_error);
        };
        if host.abandon_startup().is_err() {
            let recovery = PendingCodexRecovery::StartupHost {
                owner: owner.clone(),
                host,
                claimed,
            };
            return Err(self.needs_recovery(owner, recovery, "startup host could not be released"));
        }
        self.release_startup_host(owner, &host, claimed)
            .map_err(map_slot_error)
    }

    pub(super) async fn recover_runner_start(
        &self,
        abort: &ActivationAbortIntent,
        failure: ActivationStartFailure<CodexProcess>,
        host: Arc<RuntimeHost>,
        runner: Arc<LiveRunnerHandle>,
        active: Option<ActiveCodexOperation>,
    ) -> CodexSessionError {
        let category = ActivationAbortCategory::RuntimeHandoffFailure;
        let (ActivationStartFailure::Teardown { substep, .. }
        | ActivationStartFailure::Projection { substep, .. }
        | ActivationStartFailure::Retained { substep, .. }
        | ActivationStartFailure::OwnedByRunner { substep, .. }) = &failure;
        let substep = *substep;
        tracing::warn!(runner_start_substep = ?substep, "Codex live runner activation failed");
        match failure {
            ActivationStartFailure::Teardown { handoff, .. } => {
                let host = Some((host, true));
                self.finish_driver_abort(abort, handoff, category, substep.into(), host, active)
                    .await
            }
            ActivationStartFailure::Projection { handoff, .. } => {
                let (_, journal, _) = handoff.parts.into_parts();
                self.recover_projection_authorities(abort, journal, handoff.proof, host, active)
            }
            ActivationStartFailure::Retained { driver, .. } => {
                settle_cleanup_err(active);
                let _ = self.runtime.mark_recovery(&abort.owner);
                let _ = host.abandon_startup();
                self.retain_codex_recovery(PendingCodexRecovery::Driver {
                    abort: abort.clone(),
                    category,
                    driver,
                });
                recovery_required("runner start kept the activation driver")
            }
            ActivationStartFailure::OwnedByRunner { .. } => {
                settle_cleanup_err(active);
                let recovery = PendingCodexRecovery::Runner {
                    owner: abort.owner.clone(),
                    runner,
                };
                self.needs_recovery(
                    &abort.owner,
                    recovery,
                    "runner start left the agent running",
                )
            }
        }
    }

    pub(super) fn release_activation_slot(
        &self,
        owner: &RuntimeOwner,
    ) -> Result<(), crate::service::runtime_slot::RuntimeSlotError> {
        self.runtime
            .abort_start(owner)
            .or_else(|_| self.runtime.recover_after_zero_process(owner))
    }
}

fn settle_cleanup(active: Option<ActiveCodexOperation>) {
    if let Some(active) = active {
        active.settle(Ok(()));
    }
}

pub(super) fn settle_cleanup_err(active: Option<ActiveCodexOperation>) {
    if let Some(active) = active {
        active.settle(Err(sage_binding_codex::CodexDiscoveryRunError::Cleanup));
    }
}

fn launch_setup_error(setup: CodexLaunchSetupError) -> CodexSessionError {
    if setup == CodexLaunchSetupError::RunnerStartSignInRequired {
        CodexSessionError::SignInRequired
    } else {
        CodexSessionError::LaunchSetup(setup)
    }
}
