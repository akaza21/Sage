use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::{HostError, LiveRunnerExit, LiveRunnerHandle};
use sage_binding_codex::CodexDiscoveryRunError;
use sage_core::{limits::LIMITS, sync::lock};

use super::types::PendingCodexRecovery;
use crate::service::{
    CodexSessionError, codex_operation::ActiveCodexOperation, host::retire_preview,
    live_lanes::Lane, runtime_slot::RuntimeSlotError,
};

pub(super) const LAUNCH_ALLOWANCE: Duration = Duration::from_secs(30);

pub(in crate::service) fn deadlines() -> Result<(Instant, Instant), CodexSessionError> {
    let limits = &LIMITS.deadlines_ms;
    let cleanup = Instant::now() + Duration::from_millis(limits.ordinary_rpc);
    let reserve = limits.tree_termination.saturating_mul(2) + limits.wal_convergence;
    let operation = cleanup
        .checked_sub(Duration::from_millis(reserve))
        .filter(|operation| *operation > Instant::now())
        .ok_or(CodexSessionError::Capacity)?;
    Ok((operation, cleanup))
}

pub(super) fn after_launch(
    (operation, cleanup): (Instant, Instant),
    launched_in: Duration,
) -> (Instant, Instant) {
    let late = launched_in.min(LAUNCH_ALLOWANCE);
    (operation + late, cleanup + late)
}

impl Lane<'_> {
    pub(super) fn observe_runner(
        &self,
        owner: &RuntimeOwner,
        runner: &Arc<LiveRunnerHandle>,
        active: ActiveCodexOperation,
    ) {
        let slot = Arc::downgrade(&self.runtime);
        let weak_runner = Arc::downgrade(runner);
        let recovery = Arc::downgrade(&self.codex_recovery);
        let host = self.host.clone();
        let owner = owner.clone();
        runner.observe_exit_once(move |exit| {
            let _active = active;
            let preview_retired = retire_preview(host.as_ref(), &owner);
            if exit != LiveRunnerExit::Failed && preview_retired {
                return;
            }
            let recovered = slot
                .upgrade()
                .is_some_and(|slot| slot.mark_recovery(&owner).is_ok());
            if recovered
                && let (Some(recovery), Some(runner)) = (recovery.upgrade(), weak_runner.upgrade())
            {
                let mut retained = lock(&recovery);
                if retained.is_none() {
                    *retained = Some(PendingCodexRecovery::Runner(owner, runner));
                }
            }
        });
    }
}

pub(in crate::service) fn recovery_required(reason: &'static str) -> CodexSessionError {
    tracing::warn!(reason, "Agent session needs recovery");
    CodexSessionError::Recovery
}

pub(super) fn map_gate_error(error: CodexDiscoveryRunError) -> CodexSessionError {
    match error {
        CodexDiscoveryRunError::Busy => CodexSessionError::Capacity,
        _ => recovery_required("the agent operation gate is closed"),
    }
}

pub(super) fn map_slot_error(error: RuntimeSlotError) -> CodexSessionError {
    match error {
        RuntimeSlotError::Occupied => CodexSessionError::Capacity,
        RuntimeSlotError::Foreign => CodexSessionError::Intent,
        RuntimeSlotError::Stopping => recovery_required("the runtime slot is shutting down"),
        RuntimeSlotError::Recovery => recovery_required("the runtime slot awaits recovery"),
    }
}

pub(super) fn map_host_error(error: HostError) -> CodexSessionError {
    match error {
        HostError::Capacity => CodexSessionError::Capacity,
        HostError::RepositoryBusy(pause) => CodexSessionError::RepositoryBusy(pause),
        HostError::Intent => CodexSessionError::Intent,
        HostError::DeliveryUnknown => CodexSessionError::DeliveryUnknown,
        HostError::SteerOutcomeUnknown => CodexSessionError::SteerOutcomeUnknown,
        HostError::SignInRequired => CodexSessionError::SignInRequired,
        HostError::PromptRefused(reason) => CodexSessionError::PromptRefused(reason),
        _ => CodexSessionError::Recovery,
    }
}
