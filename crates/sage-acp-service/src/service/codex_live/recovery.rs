use std::{sync::MutexGuard, time::Instant};

use crate::service::{CodexSessionError, live_lanes::Lane};
use sage_acp_core::{TreeExit, runtime_stopped};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::{HostError, SessionTreeLease, ZeroProcessProof};
use sage_acp_store::ActivationAbortCategory;

use super::{
    helpers::recovery_required,
    types::{ActivationAbortIntent, PendingCodexRecovery},
};

impl Lane<'_> {
    pub(super) fn recovery_slot(&self) -> MutexGuard<'_, Option<PendingCodexRecovery>> {
        self.codex_recovery
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn retain_codex_recovery(&self, recovery: PendingCodexRecovery) {
        let mut retained = self.recovery_slot();
        if retained.is_none() {
            *retained = Some(recovery);
        }
    }

    pub(super) fn needs_recovery(
        &self,
        owner: &RuntimeOwner,
        recovery: PendingCodexRecovery,
        reason: &'static str,
    ) -> CodexSessionError {
        let _ = self.runtime.mark_recovery(owner);
        self.retain_codex_recovery(recovery);
        recovery_required(reason)
    }

    fn reclaim_zero_process_runner_capacity(&self, deadline: Instant) -> Result<bool, HostError> {
        let (owner, runner) = {
            let mut retained = self.recovery_slot();
            match retained.take() {
                Some(PendingCodexRecovery::Runner { owner, runner }) => (owner, runner),
                other => {
                    *retained = other;
                    return Ok(false);
                }
            }
        };
        match runner.reclaim_if_zero_before(deadline) {
            Ok(token) => self
                .shutdown_runtime_after_token(owner, token)
                .map(|()| true)
                .map_err(|recovery| {
                    self.retain_codex_recovery(recovery);
                    HostError::RecoveryRequired
                }),
            Err(error) => {
                self.retain_codex_recovery(PendingCodexRecovery::Runner { owner, runner });
                Err(error)
            }
        }
    }

    pub(in crate::service) fn reclaim_zero_process_capacity(
        &self,
        deadline: Instant,
    ) -> Result<bool, HostError> {
        if self.reclaim_zero_process_runner_capacity(deadline)? {
            return Ok(true);
        }
        self.shutdown_codex_recovery(deadline)
    }

    pub(in crate::service) fn shutdown_codex_recovery(
        &self,
        deadline: Instant,
    ) -> Result<bool, HostError> {
        if let Some(owner) = self.native_end_recovery_owner()? {
            return self
                .end_session_natively(owner)
                .map(|()| true)
                .map_err(|_| HostError::RecoveryRequired);
        }
        if let Some(reclaimed) = self.shutdown_retained_live_host_recovery(deadline)? {
            return Ok(reclaimed);
        }
        let recovery = {
            let mut retained = self.recovery_slot();
            if matches!(
                retained.as_ref(),
                Some(
                    PendingCodexRecovery::LiveHost(_)
                        | PendingCodexRecovery::LiveHostInFlight { .. }
                )
            ) {
                return Err(HostError::RecoveryRequired);
            }
            retained.take()
        };
        let Some(recovery) = recovery else {
            return Ok(false);
        };
        self.shutdown_pending(recovery, deadline)
            .map(|()| true)
            .map_err(|recovery| {
                self.retain_codex_recovery(recovery);
                HostError::RecoveryRequired
            })
    }

    #[expect(clippy::result_large_err, reason = "Err returns owned recovery state")]
    fn shutdown_pending(
        &self,
        recovery: PendingCodexRecovery,
        deadline: Instant,
    ) -> Result<(), PendingCodexRecovery> {
        if let Some(host) = recovery.startup_host()
            && host.abandon_startup().is_err()
        {
            return Err(recovery);
        }
        match recovery {
            PendingCodexRecovery::Activation { recovery } => recovery
                .shutdown_before_process_launch()
                .map_err(|recovery| PendingCodexRecovery::Activation { recovery }),
            PendingCodexRecovery::Launch {
                abort,
                category,
                lease,
                recovery,
            } => match recovery.retry_zero() {
                Ok(token) => self.shutdown_activation_after_token(abort, category, lease, token),
                Err(recovery) => Err(PendingCodexRecovery::Launch {
                    abort,
                    category,
                    lease,
                    recovery: *recovery,
                }),
            },
            PendingCodexRecovery::PreRunner {
                abort,
                category,
                lease,
                control,
            } => match control.terminate_zero_before(TreeExit::ParentShutdown, deadline) {
                Ok((_, token)) => {
                    self.shutdown_activation_after_token(abort, category, lease, token)
                }
                Err(_) => Err(PendingCodexRecovery::PreRunner {
                    abort,
                    category,
                    lease,
                    control,
                }),
            },
            PendingCodexRecovery::ZeroToken {
                abort,
                category,
                lease,
                token,
            } => self.shutdown_activation_after_token(abort, category, lease, token),
            PendingCodexRecovery::Abort {
                abort,
                category,
                lease,
                proof,
            } => self.abort_activation(abort, category, lease, proof),
            PendingCodexRecovery::ActivationCommitted { owner } => self
                .release_activation_slot(&owner)
                .map_err(|_| PendingCodexRecovery::ActivationCommitted { owner }),
            PendingCodexRecovery::Journal {
                abort,
                category,
                journal,
                proof,
                ..
            } => self.shutdown_journal(abort, category, journal, proof),
            PendingCodexRecovery::StartupHost {
                owner,
                host,
                claimed,
            } => self
                .release_startup_host(&owner, &host, claimed)
                .map_err(|_| PendingCodexRecovery::StartupHost {
                    owner,
                    host,
                    claimed,
                }),
            PendingCodexRecovery::LiveHost(_) | PendingCodexRecovery::LiveHostInFlight { .. } => {
                Err(recovery)
            }
            PendingCodexRecovery::Driver {
                abort,
                category,
                mut driver,
            } => {
                driver.fail_before_runner();
                match driver.take_zero_process_handoff_before(deadline) {
                    Ok(handoff) => {
                        let (_, journal, _) = handoff.parts.into_parts();
                        self.shutdown_journal(abort, category, journal, handoff.proof)
                    }
                    Err(failure) => Err(PendingCodexRecovery::Driver {
                        abort,
                        category,
                        driver: failure.driver,
                    }),
                }
            }
            PendingCodexRecovery::Projection {
                owner,
                lease,
                proof,
                host,
            } => match self.settle_stopped_runtime(&owner, proof) {
                Ok(proof) => {
                    drop(lease);
                    self.release_runtime_slot(owner, proof)
                }
                Err(proof) => Err(PendingCodexRecovery::Projection {
                    owner,
                    lease,
                    proof,
                    host,
                }),
            },
            PendingCodexRecovery::ProjectionToken {
                owner,
                lease,
                token,
                host,
            } => Err(
                match ZeroProcessProof::from_supervisor(owner.clone(), &token) {
                    Ok(proof) => PendingCodexRecovery::Projection {
                        owner,
                        lease,
                        proof,
                        host,
                    },
                    Err(_) => PendingCodexRecovery::ProjectionToken {
                        owner,
                        lease,
                        token,
                        host,
                    },
                },
            ),
            PendingCodexRecovery::Runner { owner, runner } => {
                match runner.shutdown_recovery_before(deadline) {
                    Ok(token) => self.shutdown_runtime_after_token(owner, token),
                    Err(_) => Err(PendingCodexRecovery::Runner { owner, runner }),
                }
            }
            PendingCodexRecovery::RuntimeZeroToken { owner, token } => {
                self.shutdown_runtime_after_token(owner, token)
            }
            PendingCodexRecovery::RuntimeProjection { owner, proof } => {
                self.shutdown_stopped_runtime(owner, proof)
            }
        }
    }

    fn settle_stopped_runtime(
        &self,
        owner: &RuntimeOwner,
        proof: ZeroProcessProof,
    ) -> Result<ZeroProcessProof, ZeroProcessProof> {
        self.sessions
            .recover_runtime_after_zero_process_retained(owner.clone(), proof, runtime_stopped())
            .map_err(|(error, proof)| {
                tracing::warn!(?error, "Stopped agent session could not be settled");
                proof
            })
    }

    #[expect(clippy::result_large_err, reason = "Err returns owned recovery state")]
    fn shutdown_stopped_runtime(
        &self,
        owner: RuntimeOwner,
        proof: ZeroProcessProof,
    ) -> Result<(), PendingCodexRecovery> {
        match self.settle_stopped_runtime(&owner, proof) {
            Ok(proof) => self.release_runtime_slot(owner, proof),
            Err(proof) => Err(PendingCodexRecovery::RuntimeProjection { owner, proof }),
        }
    }

    #[expect(clippy::result_large_err, reason = "Err returns owned recovery state")]
    pub(super) fn shutdown_runtime_after_token(
        &self,
        owner: RuntimeOwner,
        token: sage_acp_core::ZeroProcessToken,
    ) -> Result<(), PendingCodexRecovery> {
        match ZeroProcessProof::from_supervisor(owner.clone(), &token) {
            Ok(proof) => self.shutdown_stopped_runtime(owner, proof),
            Err(_) => Err(PendingCodexRecovery::RuntimeZeroToken { owner, token }),
        }
    }

    #[expect(clippy::result_large_err, reason = "Err returns owned recovery state")]
    pub(super) fn shutdown_activation_after_token(
        &self,
        abort: ActivationAbortIntent,
        category: ActivationAbortCategory,
        lease: SessionTreeLease,
        token: sage_acp_core::ZeroProcessToken,
    ) -> Result<(), PendingCodexRecovery> {
        match ZeroProcessProof::from_supervisor(abort.owner.clone(), &token) {
            Ok(proof) => self.abort_activation(abort, category, lease, proof),
            Err(_) => Err(PendingCodexRecovery::ZeroToken {
                abort,
                category,
                lease,
                token,
            }),
        }
    }

    #[expect(clippy::result_large_err, reason = "Err returns owned recovery state")]
    fn abort_activation(
        &self,
        abort: ActivationAbortIntent,
        category: ActivationAbortCategory,
        mut lease: SessionTreeLease,
        proof: ZeroProcessProof,
    ) -> Result<(), PendingCodexRecovery> {
        match lease
            .abort_activation_after_zero_process_blocking_retained(abort.command(category), proof)
        {
            Ok(_) => {
                drop(lease);
                self.release_activation_slot(&abort.owner)
                    .map_err(|_| PendingCodexRecovery::ActivationCommitted { owner: abort.owner })
            }
            Err((_, proof)) => Err(PendingCodexRecovery::Abort {
                abort,
                category,
                lease,
                proof,
            }),
        }
    }
}
