use std::time::Instant;

use sage_acp_protocol::{
    contract::{RequiredText, SageTurnId},
    lifecycle::TurnState,
    scheduler::RuntimeOwner,
};
use sage_acp_store::{ParkSessionCommand, park_session_after_zero_process};
use sage_core::sync::lock;

use super::{
    helpers::{map_slot_error, recovery_required},
    types::{LiveHostPhase, PendingCodexRecovery},
};
use crate::service::{CodexSessionError, live_lanes::Lane};

impl Lane<'_> {
    pub(crate) fn park_idle_runtime(&self, deadline: Instant) -> Result<bool, CodexSessionError> {
        let active = self.scheduler.active();
        let Some(allocation) = active.filter(|active| !active.turn_reserved) else {
            return Ok(false);
        };
        let owner = allocation.tree;
        let host = self.runtime.for_owner(&owner).ok();
        let Some(host) = host.filter(|host| host.has_shutdown_recovery()) else {
            return Ok(false);
        };
        let evicting = lock(&self.eviction)
            .take()
            .filter(|claim| claim.is_for(&host));
        let Some(claim) = evicting.or_else(|| host.claim_idle_park()) else {
            return Ok(false);
        };
        if self.scheduler.begin_idle_drain(&owner).is_err() {
            return Ok(false);
        }
        if let Err(error) = self.runtime.mark_recovery(&owner) {
            let _ = self.scheduler.cancel_idle_drain(&owner);
            return Err(map_slot_error(error));
        }
        let shut_down = host.shutdown(deadline).is_ok();
        drop(claim);
        if shut_down
            && self.scheduler.active().is_none()
            && self.runtime.release_recovered(&owner, &host).is_ok()
        {
            return Ok(true);
        }
        let phase = LiveHostPhase::ReplacementPark;
        self.retain_codex_recovery(PendingCodexRecovery::live_host(&owner, &host, phase));
        Err(recovery_required("an idle runtime could not be parked"))
    }

    pub(crate) fn can_park_idle_runtime(&self) -> bool {
        self.scheduler.active().is_some_and(|allocation| {
            !allocation.turn_reserved
                && self.runtime_has_completed_turn(&allocation.tree)
                && self
                    .runtime
                    .for_owner(&allocation.tree)
                    .is_ok_and(|host| host.has_shutdown_recovery() && host.controls_settled())
        })
    }

    pub(super) fn park_after_cancel_zero(
        &self,
        owner: &RuntimeOwner,
    ) -> Result<(), CodexSessionError> {
        let command = ParkSessionCommand {
            owner: owner.clone(),
            exit_kind: RequiredText::new("exitKind", "hostCancel")
                .map_err(|_| CodexSessionError::Recovery)?,
            now_millis: sage_core::time::now_millis(),
        };
        park_session_after_zero_process(&self.database, command)
            .map_err(|_| CodexSessionError::Recovery)?;
        self.scheduler
            .recover_owner_after_zero_process(owner)
            .map_err(|_| CodexSessionError::Recovery)?;
        self.forget_stale_owner_recovery(owner);
        Ok(())
    }

    fn forget_stale_owner_recovery(&self, owner: &RuntimeOwner) {
        let _stale = self.recovery_slot().take_if(|held| match held {
            PendingCodexRecovery::Runner(held, _) => held == owner,
            PendingCodexRecovery::LiveHost(live) => live.owner == *owner && !live.keeps_host(),
            _ => false,
        });
    }

    pub(super) fn cancel_is_durable(&self, owner: &RuntimeOwner, turn_id: &SageTurnId) -> bool {
        self.load_chat_page(owner.project_id.clone(), owner.chat_id.clone(), None)
            .is_ok_and(|page| {
                page.turns.as_slice().iter().any(|turn| {
                    turn.id == *turn_id
                        && turn.session_id == owner.session_id
                        && matches!(turn.state, TurnState::Cancelled | TurnState::Interrupted)
                })
            })
    }
}
