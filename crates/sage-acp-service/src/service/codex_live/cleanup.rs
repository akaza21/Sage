use std::{sync::Arc, time::Instant};

use sage_acp_core::{LaunchFailure, TreeExit, ZeroProcessToken};
use sage_acp_runtime::{
    ActivationStartFailure, ActivationZeroProcessHandoff, CoordinatorActivationJournal,
    CoordinatorShutdownHandoff, LiveRunnerHandle, RunnerControl, RuntimeHost, SessionTreeLease,
    StdinTransport,
};
use sage_acp_store::ActivationAbortCategory;

use super::{
    helpers::{map_slot_error, recovery_required},
    shared::CodexStdin,
    types::{
        AbortedStart, ActivationAbortIntent, CodexActivationDriver, CodexProcess,
        PendingCodexRecovery as Pending, Stopped,
    },
};
use crate::service::{CodexLaunchSetupError, CodexSessionError, live_lanes::Lane};

pub(super) struct Starting {
    pub(super) abort: ActivationAbortIntent,
    pub(super) control: RunnerControl,
    pub(super) cleanup_deadline: Instant,
}

impl Lane<'_> {
    pub(super) fn settle_journal(
        &self,
        abort: ActivationAbortIntent,
        journal: CoordinatorActivationJournal,
        token: ZeroProcessToken,
    ) -> Option<Pending> {
        match journal.into_shutdown_handoff() {
            CoordinatorShutdownHandoff::Runtime(lease) => {
                drop(lease);
                self.settle_runtime(abort.owner, Stopped::Token(token))
            }
            CoordinatorShutdownHandoff::Activation(lease) => {
                self.settle_start(AbortedStart { abort, lease }, Stopped::Token(token))
            }
        }
    }

    pub(super) async fn abort_failed_launch(
        &self,
        abort: &ActivationAbortIntent,
        lease: SessionTreeLease,
        failure: LaunchFailure,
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
                    self.retain_codex_recovery(Pending::Launch(start, recovery));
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
        token: ZeroProcessToken,
    ) -> Result<(), CodexSessionError> {
        let stopped = match Stopped::Token(token).prove(&start.abort.owner) {
            Ok(proof) => {
                let command = start.abort.command();
                let aborted = start
                    .lease
                    .abort_activation_after_zero_process(command, &proof);
                if aborted.await.is_ok() {
                    return Ok(());
                }
                Stopped::Proof(proof)
            }
            Err(stopped) => stopped,
        };
        Err(self.needs_recovery(
            Pending::Abort(start, stopped),
            "stopped start could not be recorded",
        ))
    }

    pub(super) async fn abort_before_driver(
        &self,
        starting: &Starting,
        lease: SessionTreeLease,
        stdin: &mut CodexStdin,
        setup: CodexLaunchSetupError,
    ) -> CodexSessionError {
        stdin.close();
        let (owner, control) = (&starting.abort.owner, &starting.control);
        let start = AbortedStart {
            abort: starting.abort.clone(),
            lease,
        };
        let stopped =
            control.terminate_zero_before(TreeExit::ParentShutdown, starting.cleanup_deadline);
        let Ok((_, token)) = stopped else {
            let recovery = Pending::PreRunner(start, control.clone());
            return self.needs_recovery(recovery, "setup abort left processes");
        };
        if let Err(error) = self.record_abort(start, token).await {
            return error;
        }
        if self.runtime.abort_start(owner).is_err() {
            let _ = self.runtime.mark_recovery(owner);
            return recovery_required("setup abort kept the runtime slot");
        }
        launch_setup_error(setup)
    }

    pub(super) async fn abort_driver(
        &self,
        starting: &Starting,
        mut driver: CodexActivationDriver,
        setup: CodexLaunchSetupError,
        host: Option<Arc<RuntimeHost>>,
    ) -> CodexSessionError {
        let abort = &starting.abort;
        driver.fail_before_runner();
        match driver.take_zero_process_handoff_before(starting.cleanup_deadline) {
            Ok(handoff) => self.release_driver(abort, handoff, setup, host).await,
            Err(failure) => {
                let recovery = Pending::Driver(abort.clone(), failure.driver);
                self.needs_recovery(recovery, "activation abort left processes")
            }
        }
    }

    async fn release_driver(
        &self,
        abort: &ActivationAbortIntent,
        handoff: ActivationZeroProcessHandoff<CodexProcess>,
        setup: CodexLaunchSetupError,
        host: Option<Arc<RuntimeHost>>,
    ) -> CodexSessionError {
        let abort = abort.clone();
        let owner = abort.owner.clone();
        let lease = match handoff.parts.journal.into_teardown_lease() {
            Ok(lease) => lease,
            Err(journal) => {
                let recovery = Pending::Journal {
                    abort,
                    journal: *journal,
                    token: handoff.proof,
                    host,
                };
                return self.needs_recovery(recovery, "activation journal kept its lease");
            }
        };
        let start = AbortedStart { abort, lease };
        if let Err(error) = self.record_abort(start, handoff.proof).await {
            return error;
        }
        let released = match host {
            None => self.runtime.abort_start(&owner),
            Some(host) if host.abandon_startup().is_err() => {
                let recovery = Pending::StartupHost(owner, host);
                return self.needs_recovery(recovery, "startup host could not be released");
            }
            Some(host) => self.runtime.abort_start_of(&owner, &host),
        };
        match released {
            Ok(()) => launch_setup_error(setup),
            Err(error) => map_slot_error(error),
        }
    }

    pub(super) async fn recover_runner_start(
        &self,
        starting: &Starting,
        failure: ActivationStartFailure<CodexProcess>,
        host: Arc<RuntimeHost>,
        runner: Arc<LiveRunnerHandle>,
    ) -> CodexSessionError {
        let abort = starting
            .abort
            .after(ActivationAbortCategory::RuntimeHandoffFailure);
        let owner = abort.owner.clone();
        let (ActivationStartFailure::Teardown { substep, .. }
        | ActivationStartFailure::Projection { substep, .. }
        | ActivationStartFailure::Retained { substep, .. }
        | ActivationStartFailure::OwnedByRunner { substep }) = failure;
        tracing::warn!(runner_start_substep = ?substep, "Codex live runner activation failed");
        match failure {
            ActivationStartFailure::Teardown { handoff, .. } => {
                self.release_driver(&abort, handoff, substep.into(), Some(host))
                    .await
            }
            ActivationStartFailure::Projection { handoff, .. } => {
                let _ = self.runtime.mark_recovery(&owner);
                let (journal, token) = (handoff.parts.journal, handoff.proof);
                let lease = match journal.into_recovery_lease() {
                    Ok(lease) => lease,
                    Err(journal) => {
                        let recovery = Pending::Journal {
                            abort,
                            journal: *journal,
                            token,
                            host: Some(host),
                        };
                        return self
                            .needs_recovery(recovery, "runner start kept the journal lease");
                    }
                };
                let _ = host.abandon_startup();
                let recovery = Pending::Projection {
                    owner,
                    lease,
                    stopped: Stopped::Token(token),
                    host,
                };
                self.needs_recovery(recovery, "runner start left it unsettled")
            }
            ActivationStartFailure::Retained { driver, .. } => {
                let _ = self.runtime.mark_recovery(&owner);
                let _ = host.abandon_startup();
                let recovery = Pending::Driver(abort, driver);
                self.needs_recovery(recovery, "runner start kept the activation driver")
            }
            ActivationStartFailure::OwnedByRunner { .. } => self.needs_recovery(
                Pending::Runner(owner, runner),
                "runner start left the agent running",
            ),
        }
    }
}

fn launch_setup_error(setup: CodexLaunchSetupError) -> CodexSessionError {
    if setup == CodexLaunchSetupError::RunnerStartSignInRequired {
        CodexSessionError::SignInRequired
    } else {
        CodexSessionError::LaunchSetup(setup)
    }
}
