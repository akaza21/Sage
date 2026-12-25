use std::{sync::Arc, time::Instant};

use crate::service::{CodexSessionError, live_lanes::Lane};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::RuntimeHost;

use super::{
    helpers::map_slot_error,
    types::{LiveHostRecovery, LiveHostRecoveryPhase, PendingCodexRecovery},
};

impl Lane<'_> {
    pub(super) fn native_end_recovery_owner(
        &self,
    ) -> Result<Option<RuntimeOwner>, sage_acp_runtime::HostError> {
        let retained = self.recovery_slot();
        match retained.as_ref() {
            Some(PendingCodexRecovery::LiveHost(LiveHostRecovery {
                owner,
                phase: LiveHostRecoveryPhase::NativeEnd,
                ..
            })) => Ok(Some(owner.clone())),
            Some(
                PendingCodexRecovery::LiveHost(LiveHostRecovery {
                    phase: LiveHostRecoveryPhase::NativeEndInFlight,
                    ..
                })
                | PendingCodexRecovery::LiveHostInFlight { .. },
            ) => Err(sage_acp_runtime::HostError::RecoveryRequired),
            None | Some(_) => Ok(None),
        }
    }

    pub(crate) fn end_session_natively(
        &self,
        owner: RuntimeOwner,
    ) -> Result<(), CodexSessionError> {
        let host = self.arm_native_end(&owner)?;
        let deadline = Instant::now() + sage_acp_core::close_budget();
        let left = match host.shutdown_recovery_before(deadline) {
            Ok(Some(token)) => self
                .shutdown_runtime_after_token(owner.clone(), token)
                .err(),
            Ok(None) | Err(_) => Some(PendingCodexRecovery::live_host(
                &owner,
                &host,
                LiveHostRecoveryPhase::NativeEnd,
            )),
        };
        self.settle_native_end(&owner, &host, left)
    }

    fn arm_native_end(&self, owner: &RuntimeOwner) -> Result<Arc<RuntimeHost>, CodexSessionError> {
        let mut retained = self.recovery_slot();
        let host = match retained.as_ref() {
            Some(PendingCodexRecovery::LiveHost(LiveHostRecovery {
                owner: current,
                host,
                phase: LiveHostRecoveryPhase::NativeEnd,
            })) if current == owner => Arc::clone(host),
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
        *retained = Some(PendingCodexRecovery::live_host(
            owner,
            &host,
            LiveHostRecoveryPhase::NativeEndInFlight,
        ));
        Ok(host)
    }

    fn settle_native_end(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
        left: Option<PendingCodexRecovery>,
    ) -> Result<(), CodexSessionError> {
        let mut retained = self.recovery_slot();
        let ended = left.is_none();
        match retained.as_ref() {
            Some(PendingCodexRecovery::LiveHost(LiveHostRecovery {
                owner: current,
                host: current_host,
                phase: LiveHostRecoveryPhase::NativeEndInFlight,
            })) if current == owner && Arc::ptr_eq(current_host, host) => *retained = left,
            _ => return Err(CodexSessionError::Recovery),
        }
        ended.then_some(()).ok_or(CodexSessionError::Recovery)
    }
}
