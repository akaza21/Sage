use std::{sync::Arc, time::Instant};

use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::{HostError, RuntimeHost};

use super::{
    helpers::{map_host_error, map_slot_error},
    types::{LiveHostPhase, LiveHostRecovery, PendingCodexRecovery, Stopped},
};
use crate::service::{CodexSessionError, live_lanes::Lane};

impl Lane<'_> {
    pub(in crate::service) fn has_replacement_park_recovery(&self) -> bool {
        matches!(
            self.recovery_slot().as_ref(),
            Some(PendingCodexRecovery::LiveHost(live)) if live.is_parked()
        )
    }

    pub(super) fn take_live_host(
        &self,
        wanted: impl FnOnce(&LiveHostRecovery) -> bool,
    ) -> Option<LiveHostRecovery> {
        let mut retained = self.recovery_slot();
        let Some(PendingCodexRecovery::LiveHost(live)) = retained.as_mut() else {
            return None;
        };
        if live.in_flight() || !wanted(live) {
            return None;
        }
        Some(LiveHostRecovery {
            owner: live.owner.clone(),
            host: Arc::clone(&live.host),
            phase: std::mem::replace(&mut live.phase, LiveHostPhase::InFlight),
        })
    }

    /// True when nothing of the recovery is left.
    pub(super) fn return_live_host(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
        left: Option<PendingCodexRecovery>,
    ) -> bool {
        let settled = left.is_none();
        let mut retained = self.recovery_slot();
        let ours = matches!(
            retained.as_ref(),
            Some(PendingCodexRecovery::LiveHost(live)) if live.in_flight() && live.is_for(owner, host)
        );
        if ours {
            *retained = left;
        }
        ours && settled
    }

    pub(super) fn retain_live_host_error(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
        phase: LiveHostPhase,
        error: HostError,
    ) -> CodexSessionError {
        tracing::warn!(
            recovery_checkpoint = "codex_live.send_or_cancel.host_operation",
            host_error = ?error,
            "Codex live host operation failed"
        );
        if requires_live_recovery(&error) {
            self.retain_live_failure(owner, host, phase);
        }
        map_host_error(error)
    }

    pub(in crate::service) fn retain_config_effect_recovery(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
    ) {
        self.retain_live_failure(owner, host, LiveHostPhase::ConfigEffect);
    }

    pub(super) fn retain_live_failure(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
        phase: LiveHostPhase,
    ) {
        let mut retained = self.recovery_slot();
        if retained.is_none() && self.runtime.mark_recovery(owner).is_ok() {
            *retained = Some(PendingCodexRecovery::live_host(owner, host, phase));
        }
    }

    pub(super) fn shutdown_live_host(
        &self,
        recovery: LiveHostRecovery,
        deadline: Instant,
    ) -> Option<PendingCodexRecovery> {
        let parked = recovery.is_parked();
        let LiveHostRecovery { owner, host, phase } = recovery;
        let phase = if let LiveHostPhase::Closed(intent, outcome, shutdown) = phase {
            let left = self.converge_closed_shutdown(&owner, &host, shutdown, deadline);
            LiveHostPhase::Closed(intent, outcome, left.err()?)
        } else {
            if parked
                && host.shutdown(deadline).is_ok()
                && self.scheduler.active().is_none()
                && self.runtime.release_recovered(&owner, &host).is_ok()
            {
                return None;
            }
            match host.shutdown_recovery_before(deadline) {
                Ok(Some(token)) => return self.settle_runtime(owner, Stopped::Token(token)),
                Ok(None) if !parked && self.runtime.recover_after_zero_process(&owner).is_ok() => {
                    return None;
                }
                Ok(None) | Err(_) => phase,
            }
        };
        Some(PendingCodexRecovery::live_host(&owner, &host, phase))
    }

    pub(crate) fn end_session_natively(
        &self,
        owner: RuntimeOwner,
    ) -> Result<(), CodexSessionError> {
        let host = self.arm_native_end(&owner)?;
        let left = match host.shutdown_recovery_before(RuntimeHost::close_deadline()) {
            Ok(Some(token)) => self.settle_runtime(owner.clone(), Stopped::Token(token)),
            Ok(None) | Err(_) => {
                let phase = LiveHostPhase::NativeEnd;
                Some(PendingCodexRecovery::live_host(&owner, &host, phase))
            }
        };
        self.return_live_host(&owner, &host, left)
            .then_some(())
            .ok_or(CodexSessionError::Recovery)
    }

    fn arm_native_end(&self, owner: &RuntimeOwner) -> Result<Arc<RuntimeHost>, CodexSessionError> {
        let mut retained = self.recovery_slot();
        let host = match retained.as_ref() {
            Some(PendingCodexRecovery::LiveHost(live))
                if live.owner == *owner && live.ends_natively() =>
            {
                Arc::clone(&live.host)
            }
            Some(_) => return Err(CodexSessionError::Recovery),
            None => {
                let host = self.runtime.for_owner(owner).map_err(map_slot_error)?;
                if !host.has_shutdown_recovery() {
                    return Err(CodexSessionError::Recovery);
                }
                self.runtime.mark_recovery(owner).map_err(map_slot_error)?;
                host
            }
        };
        let phase = LiveHostPhase::InFlight;
        *retained = Some(PendingCodexRecovery::live_host(owner, &host, phase));
        Ok(host)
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
