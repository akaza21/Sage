use std::{sync::Arc, time::Instant};

use crate::service::{CodexSessionError, live_lanes::Lane};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::{HostError, RuntimeHost};

use super::{
    helpers::map_host_error,
    types::{LiveHostRecovery, LiveHostRecoveryPhase, PendingCodexRecovery},
};

impl Lane<'_> {
    pub(in crate::service) fn has_replacement_park_recovery(&self) -> bool {
        matches!(
            self.recovery_slot().as_ref(),
            Some(PendingCodexRecovery::LiveHost(LiveHostRecovery {
                phase: LiveHostRecoveryPhase::ReplacementPark,
                ..
            }))
        )
    }

    pub(super) fn take_live_host_recovery(
        &self,
        wanted: impl FnOnce(&LiveHostRecovery) -> bool,
    ) -> Option<LiveHostRecovery> {
        let mut retained = self.recovery_slot();
        match retained.take() {
            Some(PendingCodexRecovery::LiveHost(recovery)) if wanted(&recovery) => {
                *retained = Some(PendingCodexRecovery::LiveHostInFlight {
                    owner: recovery.owner.clone(),
                    host: Arc::clone(&recovery.host),
                });
                Some(recovery)
            }
            other => {
                *retained = other;
                None
            }
        }
    }

    pub(super) fn replace_live_host_inflight_recovery(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
        replacement: Option<PendingCodexRecovery>,
    ) -> bool {
        let mut retained = self.recovery_slot();
        if !matches!(
            retained.as_ref(),
            Some(PendingCodexRecovery::LiveHostInFlight {
                owner: current_owner,
                host: current_host,
            }) if current_owner == owner && Arc::ptr_eq(current_host, host)
        ) {
            return false;
        }
        *retained = replacement;
        true
    }

    pub(super) fn has_runtime_recovery_for(&self, owner: &RuntimeOwner) -> bool {
        let retained = self.recovery_slot();
        matches!(
            retained.as_ref(),
            Some(PendingCodexRecovery::RuntimeZeroToken {
                owner: retained_owner,
                ..
            } | PendingCodexRecovery::RuntimeProjection {
                owner: retained_owner,
                ..
            }) if retained_owner == owner
        )
    }

    pub(super) fn retain_live_host_error(
        &self,
        owner: RuntimeOwner,
        host: Arc<RuntimeHost>,
        phase: LiveHostRecoveryPhase,
        error: HostError,
    ) -> CodexSessionError {
        tracing::warn!(
            recovery_checkpoint = "codex_live.send_or_cancel.host_operation",
            host_error = ?error,
            "Codex live host operation failed"
        );
        if requires_live_recovery(&error) {
            self.retain_live_failure_recovery(owner, host, phase);
        }
        map_host_error(error)
    }

    pub(in crate::service) fn retain_config_effect_recovery(
        &self,
        owner: RuntimeOwner,
        host: Arc<RuntimeHost>,
    ) {
        self.retain_live_failure_recovery(owner, host, LiveHostRecoveryPhase::ConfigEffect);
    }

    pub(super) fn retain_live_failure_recovery(
        &self,
        owner: RuntimeOwner,
        host: Arc<RuntimeHost>,
        phase: LiveHostRecoveryPhase,
    ) {
        let mut retained = self.recovery_slot();
        if retained.is_none() && self.runtime.mark_recovery(&owner).is_ok() {
            *retained = Some(PendingCodexRecovery::live_host(&owner, &host, phase));
        }
    }

    pub(super) fn shutdown_retained_live_host_recovery(
        &self,
        deadline: Instant,
    ) -> Result<Option<bool>, HostError> {
        let Some(recovery) =
            self.take_live_host_recovery(|recovery| !recovery.phase.ends_natively())
        else {
            return Ok(None);
        };
        let owner = recovery.owner.clone();
        let host = Arc::clone(&recovery.host);
        let left = self.shutdown_live_host_recovery(recovery, deadline);
        let settled = left.is_none();
        if self.replace_live_host_inflight_recovery(&owner, &host, left) && settled {
            Ok(Some(true))
        } else {
            Err(HostError::RecoveryRequired)
        }
    }

    pub(super) fn shutdown_live_host_recovery(
        &self,
        recovery: LiveHostRecovery,
        deadline: Instant,
    ) -> Option<PendingCodexRecovery> {
        let LiveHostRecovery { owner, host, phase } = recovery;
        let phase = match phase {
            LiveHostRecoveryPhase::Closed {
                intent,
                outcome,
                authority,
            } => {
                let authority = self
                    .converge_closed_shutdown(&owner, &host, authority, true, deadline)
                    .err()?;
                LiveHostRecoveryPhase::Closed {
                    intent,
                    outcome,
                    authority,
                }
            }
            LiveHostRecoveryPhase::NativeEndInFlight => phase,
            phase => {
                let parked = matches!(phase, LiveHostRecoveryPhase::ReplacementPark);
                if parked
                    && host.shutdown(deadline).is_ok()
                    && self.scheduler.active().is_none()
                    && self.runtime.release_recovered(&owner, &host).is_ok()
                {
                    return None;
                }
                match host.shutdown_recovery_before(deadline) {
                    Ok(Some(token)) => {
                        return self.shutdown_runtime_after_token(owner, token).err();
                    }
                    Ok(None)
                        if !parked
                            && !phase.ends_natively()
                            && self.runtime.recover_after_zero_process(&owner).is_ok() =>
                    {
                        return None;
                    }
                    Ok(None) | Err(_) => phase,
                }
            }
        };
        Some(PendingCodexRecovery::live_host(&owner, &host, phase))
    }
}

pub(super) fn requires_live_recovery(error: &HostError) -> bool {
    matches!(
        error,
        HostError::Unavailable
            | HostError::DeliveryUnknown
            | HostError::RetryExhausted
            | HostError::RecoveryRequired
            | HostError::Deadline
            | HostError::Closed
    )
}
