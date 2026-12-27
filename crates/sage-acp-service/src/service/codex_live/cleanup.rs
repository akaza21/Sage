use std::{
    sync::Arc,
    time::{Duration, Instant},
};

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
    types::{
        AbortedStart, ActivationAbortIntent, CodexActivationDriver, CodexProcess,
        PendingCodexRecovery,
    },
};

const LAST_WORDS_WAIT: Duration = Duration::from_millis(500);

impl Lane<'_> {
    #[expect(clippy::result_large_err, reason = "Err returns owned recovery state")]
    pub(super) fn shutdown_journal(
        &self,
        abort: ActivationAbortIntent,
        journal: CoordinatorActivationJournal,
        proof: sage_acp_core::ZeroProcessToken,
    ) -> Result<(), PendingCodexRecovery> {
        match journal.into_shutdown_handoff() {
            CoordinatorShutdownHandoff::Runtime(lease) => {
                drop(lease);
                self.shutdown_runtime_after_token(abort.owner, proof)
            }
            CoordinatorShutdownHandoff::Activation(lease) => {
                self.shutdown_activation_after_token(AbortedStart { abort, lease }, proof)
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
        lease: SessionTreeLease,
        failure: sage_acp_core::LaunchFailure,
    ) -> CodexSessionError {
        let launch_error = failure.error();
        let start = AbortedStart {
            abort: abort.after(ActivationAbortCategory::LaunchFailure),
            lease,
        };
        let token = match failure.into_zero_process() {
            Ok(token) => token,
            Err(failure) => {
                let _ = self.runtime.mark_recovery(&abort.owner);
                if let Ok((_, recovery)) = failure.into_recovery() {
                    self.retain_codex_recovery(PendingCodexRecovery::Launch { start, recovery });
                }
                return recovery_required("failed launch left processes");
            }
        };
        if let Err(error) = self.record_abort(start, token).await {
            return error;
        }
        match self.runtime.abort_start(&abort.owner) {
            Ok(()) => CodexSessionError::LaunchFailure(launch_error),
            Err(error) => map_slot_error(error),
        }
    }

    async fn record_abort(
        &self,
        mut start: AbortedStart,
        token: sage_acp_core::ZeroProcessToken,
    ) -> Result<(), CodexSessionError> {
        let owner = start.abort.owner.clone();
        let Ok(proof) = ZeroProcessProof::from_supervisor(owner.clone(), &token) else {
            let recovery = PendingCodexRecovery::ZeroToken { start, token };
            return Err(self.needs_recovery(&owner, recovery, "stopped start's proof is foreign"));
        };
        let command = start.abort.command();
        let aborted = start
            .lease
            .abort_activation_after_zero_process(command, &proof)
            .await;
        aborted.map(drop).map_err(|_| {
            let recovery = PendingCodexRecovery::Abort { start, proof };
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
                drop(active);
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
        let start = AbortedStart {
            abort: abort.clone(),
            lease,
        };
        let Ok((_, token)) =
            control.terminate_zero_before(TreeExit::ParentShutdown, cleanup_deadline)
        else {
            let control = control.clone();
            let recovery = PendingCodexRecovery::PreRunner { start, control };
            return Err(self.needs_recovery(&abort.owner, recovery, "setup abort left processes"));
        };
        self.record_abort(start, token).await?;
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
        driver.fail_before_runner();
        let handoff = match driver.take_zero_process_handoff_before(cleanup_deadline) {
            Ok(handoff) => handoff,
            Err(failure) => {
                let recovery = PendingCodexRecovery::Driver {
                    abort: abort.clone(),
                    driver: failure.driver,
                };
                drop(active);
                return self.needs_recovery(
                    &abort.owner,
                    recovery,
                    "activation abort left processes",
                );
            }
        };
        self.finish_driver_abort(abort, handoff, launch_setup, host, active)
            .await
    }

    async fn finish_driver_abort(
        &self,
        abort: &ActivationAbortIntent,
        handoff: ActivationZeroProcessHandoff<CodexProcess>,
        launch_setup: CodexLaunchSetupError,
        host: Option<(Arc<RuntimeHost>, bool)>,
        active: Option<ActiveCodexOperation>,
    ) -> CodexSessionError {
        match self.release_driver(abort, handoff, host).await {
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
        host: Option<(Arc<RuntimeHost>, bool)>,
    ) -> Result<(), CodexSessionError> {
        let owner = &abort.owner;
        let journal = handoff.parts.journal;
        let lease = match journal.into_teardown_lease() {
            Ok(lease) => lease,
            Err(journal) => {
                let recovery = PendingCodexRecovery::Journal {
                    abort: abort.clone(),
                    journal: *journal,
                    proof: handoff.proof,
                    host,
                };
                let reason = "activation journal kept its lease";
                return Err(self.needs_recovery(owner, recovery, reason));
            }
        };
        let start = AbortedStart {
            abort: abort.clone(),
            lease,
        };
        self.record_abort(start, handoff.proof).await?;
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
        let abort = &abort.after(ActivationAbortCategory::RuntimeHandoffFailure);
        let (ActivationStartFailure::Teardown { substep, .. }
        | ActivationStartFailure::Projection { substep, .. }
        | ActivationStartFailure::Retained { substep, .. }
        | ActivationStartFailure::OwnedByRunner { substep, .. }) = &failure;
        let substep = *substep;
        tracing::warn!(runner_start_substep = ?substep, "Codex live runner activation failed");
        match failure {
            ActivationStartFailure::Teardown { handoff, .. } => {
                let host = Some((host, true));
                let error = self
                    .finish_driver_abort(abort, handoff, substep.into(), host, active)
                    .await;
                let said = runner.last_words(Instant::now() + LAST_WORDS_WAIT);
                error.quoting(said)
            }
            ActivationStartFailure::Projection { handoff, .. } => {
                let journal = handoff.parts.journal;
                self.recover_projection_authorities(abort, journal, handoff.proof, host, active)
            }
            ActivationStartFailure::Retained { driver, .. } => {
                drop(active);
                let _ = self.runtime.mark_recovery(&abort.owner);
                let _ = host.abandon_startup();
                self.retain_codex_recovery(PendingCodexRecovery::Driver {
                    abort: abort.clone(),
                    driver,
                });
                recovery_required("runner start kept the activation driver")
            }
            ActivationStartFailure::OwnedByRunner { .. } => {
                drop(active);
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

fn launch_setup_error(setup: CodexLaunchSetupError) -> CodexSessionError {
    if setup == CodexLaunchSetupError::RunnerStartSignInRequired {
        CodexSessionError::SignInRequired
    } else {
        CodexSessionError::LaunchSetup(setup)
    }
}
