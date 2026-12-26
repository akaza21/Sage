use std::{
    sync::{Arc, atomic::Ordering},
    time::Instant,
};

use sage_acp_core::PromptSendError;
use sage_acp_protocol::{intent::BindingId, scheduler::RuntimeOwner};
use sage_acp_runtime::{
    HostError, HostOutcome, HostPromptIntent, HostSteerIntent, RuntimeHost, log_prompt_failed,
};

use super::{
    helpers::{map_host_error, map_slot_error},
    live_commands::host_failed_closed,
    live_recovery::requires_live_recovery,
    types::LiveHostPhase,
};
use crate::service::{
    AcpService, CodexSessionError, SessionDispatchError, live_lanes::Lane,
    runtime_slot::RuntimeSlotError,
};

impl AcpService {
    pub fn dispatch_session_steer(
        &self,
        binding_id: &BindingId,
        intent: HostSteerIntent,
    ) -> Result<HostOutcome, SessionDispatchError> {
        let steers = self
            .resolve_session_binding(binding_id)
            .ok()
            .and_then(|binding| binding.supported_capabilities().ok())
            .is_some_and(|capabilities| capabilities.active_turn_steer);
        if !steers {
            return Err(SessionDispatchError::Binding);
        }
        let lane = self
            .lane_for(&intent.owner)
            .ok_or(CodexSessionError::Intent)?;
        Ok(lane.steer_codex_turn(intent)?)
    }
}

impl Lane<'_> {
    fn steer_codex_turn(&self, intent: HostSteerIntent) -> Result<HostOutcome, CodexSessionError> {
        let owner = intent.owner.clone();
        let host = self.runtime.for_owner(&owner).map_err(map_slot_error)?;
        host.steer(intent).map_err(|error| {
            self.retain_live_host_error(&owner, &host, LiveHostPhase::SendEffect, error)
        })
    }

    pub(crate) fn send_session_turn(
        &self,
        intent: HostPromptIntent,
    ) -> Result<HostOutcome, PromptSendError<CodexSessionError>> {
        let started = Instant::now();
        let owner = intent.command.owner.clone();
        let host = self.runtime.for_owner(&owner).map_err(|error| {
            self.recover_failed_session(&owner);
            log_prompt_failed(
                "service.runtime_owner",
                started,
                &error,
                owner.runtime_epoch,
            );
            PromptSendError::not_started(map_slot_error(error))
        })?;
        host.send(intent).map_err(|failure| {
            if failure.error == HostError::SignInRequired
                || requires_live_recovery(&failure.error)
                || host_failed_closed(&host)
            {
                self.settle_refused_prompt(&owner, &host, &failure.error);
                return failure.map(|error| match map_host_error(error) {
                    CodexSessionError::Intent => CodexSessionError::Recovery,
                    error => error,
                });
            }
            let slot_error = self.runtime.for_owner(&owner).err();
            let lifecycle = host.lifecycle.load(Ordering::Acquire);
            log_prompt_failed(
                "service.host_send",
                started,
                &failure.error,
                ("slot_error", slot_error, "lifecycle", lifecycle),
            );
            failure.map(map_host_error)
        })
    }

    fn settle_refused_prompt(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
        error: &HostError,
    ) {
        tracing::warn!(
            recovery_checkpoint = "codex_live.send.refused",
            runtime_epoch = owner.runtime_epoch.get(),
            host_error = ?error,
            "The prompt was not confirmed; settling the turn and releasing the runtime"
        );
        self.retain_live_failure(owner, host, LiveHostPhase::SendEffect);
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
            let _ = self.shutdown_codex_recovery(RuntimeHost::close_deadline());
        });
    }
}
