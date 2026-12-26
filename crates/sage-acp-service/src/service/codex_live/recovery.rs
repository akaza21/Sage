use std::{sync::MutexGuard, time::Instant};

use sage_acp_core::{TreeExit, runtime_stopped};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::{HostError, ZeroProcessProof};
use sage_core::sync::lock;

use super::{
    helpers::recovery_required,
    types::{AbortedStart, PendingCodexRecovery as Pending, Stopped},
};
use crate::service::{CodexSessionError, live_lanes::Lane};

impl Lane<'_> {
    pub(super) fn recovery_slot(&self) -> MutexGuard<'_, Option<Pending>> {
        lock(&self.codex_recovery)
    }

    pub(super) fn retain_codex_recovery(&self, recovery: Pending) {
        let mut retained = self.recovery_slot();
        if retained.is_none() {
            *retained = Some(recovery);
        }
    }

    pub(super) fn needs_recovery(
        &self,
        recovery: Pending,
        reason: &'static str,
    ) -> CodexSessionError {
        let _ = self.runtime.mark_recovery(recovery.owner());
        self.retain_codex_recovery(recovery);
        recovery_required(reason)
    }

    fn keep_left(&self, left: Option<Pending>) -> Result<bool, HostError> {
        let Some(left) = left else {
            return Ok(true);
        };
        self.retain_codex_recovery(left);
        Err(HostError::RecoveryRequired)
    }

    pub(super) fn reclaim_zero_process_capacity(
        &self,
        deadline: Instant,
    ) -> Result<bool, HostError> {
        let is_runner = |held: &mut Pending| matches!(held, Pending::Runner(..));
        let runner = self.recovery_slot().take_if(is_runner);
        let Some(Pending::Runner(owner, runner)) = runner else {
            return self.shutdown_codex_recovery(deadline);
        };
        match runner.reclaim_if_zero_before(deadline) {
            Ok(token) => self.keep_left(self.settle_runtime(owner, Stopped::Token(token))),
            Err(error) => {
                self.retain_codex_recovery(Pending::Runner(owner, runner));
                Err(error)
            }
        }
    }

    pub(in crate::service) fn shutdown_codex_recovery(
        &self,
        deadline: Instant,
    ) -> Result<bool, HostError> {
        let ends_natively = match self.recovery_slot().as_ref() {
            Some(Pending::LiveHost(live)) if live.in_flight() => {
                return Err(HostError::RecoveryRequired);
            }
            Some(Pending::LiveHost(live)) => live.ends_natively().then(|| live.owner.clone()),
            _ => None,
        };
        if let Some(owner) = ends_natively {
            return self
                .end_session_natively(owner)
                .map(|()| true)
                .map_err(|_| HostError::RecoveryRequired);
        }
        if let Some(live) = self.take_live_host(|live| !live.ends_natively()) {
            let (owner, host) = (live.owner.clone(), live.host.clone());
            let left = self.shutdown_live_host(live, deadline);
            return self
                .return_live_host(&owner, &host, left)
                .then_some(true)
                .ok_or(HostError::RecoveryRequired);
        }
        let recovery = {
            let mut retained = self.recovery_slot();
            if matches!(&*retained, Some(Pending::LiveHost(_))) {
                return Err(HostError::RecoveryRequired);
            }
            retained.take()
        };
        recovery.map_or(Ok(false), |recovery| {
            self.keep_left(self.shutdown_pending(recovery, deadline))
        })
    }

    fn shutdown_pending(&self, recovery: Pending, deadline: Instant) -> Option<Pending> {
        if let Some(host) = recovery.startup_host()
            && host.abandon_startup().is_err()
        {
            return Some(recovery);
        }
        match recovery {
            Pending::Activation(recovery) => recovery
                .shutdown_before_process_launch()
                .err()
                .map(Pending::Activation),
            Pending::Launch(start, recovery) => match recovery.retry_zero() {
                Ok(token) => self.settle_start(start, Stopped::Token(token)),
                Err(recovery) => Some(Pending::Launch(start, *recovery)),
            },
            Pending::PreRunner(start, control) => {
                match control.terminate_zero_before(TreeExit::ParentShutdown, deadline) {
                    Ok((_, token)) => self.settle_start(start, Stopped::Token(token)),
                    Err(_) => Some(Pending::PreRunner(start, control)),
                }
            }
            Pending::Abort(start, stopped) => self.settle_start(start, stopped),
            Pending::ActivationCommitted(owner) => self.release_committed_start(owner),
            Pending::Journal {
                abort,
                journal,
                token,
                ..
            } => self.settle_journal(abort, journal, token),
            Pending::StartupHost(owner, host) => match self.runtime.abort_start_of(&owner, &host) {
                Ok(()) => None,
                Err(_) => Some(Pending::StartupHost(owner, host)),
            },
            Pending::LiveHost(_) => Some(recovery),
            Pending::Driver(abort, mut driver) => {
                driver.fail_before_runner();
                match driver.take_zero_process_handoff_before(deadline) {
                    Ok(handoff) => self.settle_journal(abort, handoff.parts.journal, handoff.proof),
                    Err(failure) => Some(Pending::Driver(abort, failure.driver)),
                }
            }
            Pending::Projection {
                owner,
                lease,
                stopped,
                host,
            } => match self.settle_stopped(&owner, stopped) {
                Ok(proof) => {
                    drop(lease);
                    self.release_runtime(owner, proof)
                }
                Err(stopped) => Some(Pending::Projection {
                    owner,
                    lease,
                    stopped,
                    host,
                }),
            },
            Pending::Runner(owner, runner) => match runner.shutdown_recovery_before(deadline) {
                Ok(token) => self.settle_runtime(owner, Stopped::Token(token)),
                Err(_) => Some(Pending::Runner(owner, runner)),
            },
            Pending::Runtime(owner, stopped) => self.settle_runtime(owner, stopped),
        }
    }

    fn settle_stopped(
        &self,
        owner: &RuntimeOwner,
        stopped: Stopped,
    ) -> Result<ZeroProcessProof, Stopped> {
        let proof = stopped.prove(owner)?;
        let settled =
            self.sessions
                .recover_runtime_after_zero_process(owner, &proof, runtime_stopped());
        match settled {
            Ok(()) => Ok(proof),
            Err(error) => {
                tracing::warn!(?error, "Stopped agent session could not be settled");
                Err(Stopped::Proof(proof))
            }
        }
    }

    fn release_runtime(&self, owner: RuntimeOwner, proof: ZeroProcessProof) -> Option<Pending> {
        let released = self.runtime.recover_after_zero_process(&owner);
        released
            .is_err()
            .then(|| Pending::Runtime(owner, Stopped::Proof(proof)))
    }

    pub(super) fn settle_runtime(&self, owner: RuntimeOwner, stopped: Stopped) -> Option<Pending> {
        match self.settle_stopped(&owner, stopped) {
            Ok(proof) => self.release_runtime(owner, proof),
            Err(stopped) => Some(Pending::Runtime(owner, stopped)),
        }
    }

    pub(super) fn settle_start(
        &self,
        mut start: AbortedStart,
        stopped: Stopped,
    ) -> Option<Pending> {
        let proof = match stopped.prove(&start.abort.owner) {
            Ok(proof) => proof,
            Err(stopped) => return Some(Pending::Abort(start, stopped)),
        };
        let command = start.abort.command();
        let aborted = start
            .lease
            .abort_activation_after_zero_process_blocking(command, &proof);
        if aborted.is_err() {
            return Some(Pending::Abort(start, Stopped::Proof(proof)));
        }
        let AbortedStart { abort, lease } = start;
        drop(lease);
        self.release_committed_start(abort.owner)
    }

    fn release_committed_start(&self, owner: RuntimeOwner) -> Option<Pending> {
        let released = self
            .runtime
            .abort_start(&owner)
            .or_else(|_| self.runtime.recover_after_zero_process(&owner));
        released
            .is_err()
            .then_some(Pending::ActivationCommitted(owner))
    }
}
