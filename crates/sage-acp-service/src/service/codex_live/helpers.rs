use std::{
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use crate::service::{
    AcpHost, CodexSessionError, RuntimeSlot, codex_operation::ActiveCodexOperation,
    host::retire_preview, runtime_slot::RuntimeSlotError,
};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::{HostError, LiveRunnerExit, LiveRunnerHandle};
use sage_core::limits::LIMITS;

use super::types::PendingCodexRecovery;

pub(super) const LAUNCH_ALLOWANCE: Duration = Duration::from_secs(30);

pub(in crate::service) fn deadlines() -> Result<(Instant, Instant), CodexSessionError> {
    let cleanup = Instant::now() + Duration::from_millis(LIMITS.deadlines_ms.ordinary_rpc);
    let reserve = Duration::from_millis(
        LIMITS.deadlines_ms.tree_termination.saturating_mul(2)
            + LIMITS.deadlines_ms.wal_convergence,
    );
    let operation = cleanup
        .checked_sub(reserve)
        .ok_or(CodexSessionError::Capacity)?;
    (operation > Instant::now())
        .then_some((operation, cleanup))
        .ok_or(CodexSessionError::Capacity)
}

pub(super) fn after_launch(
    (operation, cleanup): (Instant, Instant),
    launched_in: Duration,
) -> (Instant, Instant) {
    let late = launched_in.min(LAUNCH_ALLOWANCE);
    (operation + late, cleanup + late)
}

#[expect(
    clippy::too_many_arguments,
    reason = "the exit observer owns every handle the finished runner releases"
)]
pub(super) fn observe_runner(
    slot: &Arc<RuntimeSlot>,
    owner: &RuntimeOwner,
    runner: &Arc<LiveRunnerHandle>,
    recovery: &Arc<std::sync::Mutex<Option<PendingCodexRecovery>>>,
    active: Arc<std::sync::Mutex<Option<ActiveCodexOperation>>>,
    files: Arc<std::sync::Mutex<crate::service::prompt_files::FileStages>>,
    host: Option<Arc<dyn AcpHost>>,
    #[cfg(any(debug_assertions, feature = "diagnostics"))] identity: Arc<
        crate::service::runtime_identity::CodexRuntimeIdentityLedger,
    >,
) {
    let slot: Weak<RuntimeSlot> = Arc::downgrade(slot);
    let weak_runner = Arc::downgrade(runner);
    let recovery = Arc::downgrade(recovery);
    let owner = owner.clone();
    runner.observe_exit_once(move |exit| {
        files
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear_chat(owner.project_id.as_str(), owner.chat_id.as_str());
        #[cfg(any(debug_assertions, feature = "diagnostics"))]
        identity.clear_exact(&owner);
        let preview_retired = retire_preview(host.as_ref(), &owner);
        if exit == LiveRunnerExit::Failed || !preview_retired {
            let recovered = slot
                .upgrade()
                .is_some_and(|slot| slot.mark_recovery(&owner).is_ok());
            if recovered
                && let (Some(recovery), Some(runner)) = (recovery.upgrade(), weak_runner.upgrade())
            {
                let mut retained = recovery
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if retained.is_none() {
                    *retained = Some(PendingCodexRecovery::Runner {
                        owner: owner.clone(),
                        runner,
                    });
                }
            }
            if let Some(active) = active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
            {
                active.settle(Err(sage_binding_codex::CodexDiscoveryRunError::Cleanup));
            }
        } else if let Some(active) = active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            active.settle(Ok(()));
        }
    });
}

pub(in crate::service) fn recovery_required(reason: &'static str) -> CodexSessionError {
    tracing::warn!(reason, "Agent session needs recovery");
    CodexSessionError::Recovery
}

pub(super) fn map_gate_error(
    error: sage_binding_codex::CodexDiscoveryRunError,
) -> CodexSessionError {
    match error {
        sage_binding_codex::CodexDiscoveryRunError::Busy => CodexSessionError::Capacity,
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
