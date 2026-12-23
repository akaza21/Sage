use std::{sync::Arc, time::Instant};

use crate::service::{CodexSessionError, live_lanes::Lane, runtime_slot::RuntimeSlotError};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::{HostError, RuntimeHost};

use super::types::LiveHostRecoveryPhase;

impl Lane<'_> {
    pub(super) fn settle_refused_prompt(
        &self,
        owner: RuntimeOwner,
        host: Arc<RuntimeHost>,
        error: &HostError,
    ) {
        tracing::warn!(
            recovery_checkpoint = "codex_live.send.refused",
            runtime_epoch = owner.runtime_epoch.get(),
            host_error = ?error,
            "The prompt was not confirmed; settling the turn and releasing the runtime"
        );
        self.retain_live_failure_recovery(owner, host, LiveHostRecoveryPhase::SendEffect);
        self.recover_failed_runtime();
    }

    pub(crate) fn recover_failed_session(&self, owner: &RuntimeOwner) -> bool {
        let failed = matches!(
            self.runtime.for_owner(owner),
            Err(RuntimeSlotError::Recovery)
        );
        if failed {
            self.recover_failed_runtime();
        }
        failed
    }

    fn recover_failed_runtime(&self) {
        sage_core::blocking::in_place(|| {
            let _ = self.shutdown_codex_recovery(close_deadline());
        });
    }

    pub(super) fn host_failed_closed(&self, host: &Arc<RuntimeHost>) -> bool {
        matches!(host.state(), Ok(sage_acp_runtime::HostState::Recovery))
    }

    pub(super) fn settle_cancel_on_failed_host(
        &self,
        owner: RuntimeOwner,
        turn_id: sage_acp_protocol::contract::SageTurnId,
        host: Arc<RuntimeHost>,
    ) -> Result<sage_acp_runtime::HostOutcome, CodexSessionError> {
        self.retain_live_failure_recovery(owner.clone(), host, LiveHostRecoveryPhase::CancelEffect);
        let _ = self.shutdown_codex_recovery(close_deadline());
        self.settled_cancel_outcome(&owner, &turn_id)
    }

    pub(super) fn settled_cancel_outcome(
        &self,
        owner: &RuntimeOwner,
        turn_id: &sage_acp_protocol::contract::SageTurnId,
    ) -> Result<sage_acp_runtime::HostOutcome, CodexSessionError> {
        if self.turn_is_terminal(owner, turn_id) {
            Ok(sage_acp_runtime::HostOutcome::CancelQueued)
        } else {
            Err(CodexSessionError::Recovery)
        }
    }
}

fn close_deadline() -> Instant {
    Instant::now() + sage_acp_core::close_budget()
}
