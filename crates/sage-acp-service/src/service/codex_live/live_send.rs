use std::time::Instant;

use crate::service::{CodexSessionError, live_lanes::Lane};
use sage_acp_protocol::scheduler::RuntimeOwner;

use super::{
    helpers::{map_host_error, map_slot_error},
    types::LiveHostRecoveryPhase,
};

impl Lane<'_> {
    pub(crate) fn send_session_turn(
        &self,
        intent: sage_acp_runtime::HostPromptIntent,
    ) -> Result<sage_acp_runtime::HostOutcome, sage_acp_core::PromptSendError<CodexSessionError>>
    {
        let started = Instant::now();
        let owner = RuntimeOwner {
            project_id: intent.command.project_id.clone(),
            chat_id: intent.command.chat_id.clone(),
            session_id: intent.command.session_id.clone(),
            runtime_epoch: intent.command.runtime_epoch,
        };
        let host = self
            .runtime
            .for_owner(&owner)
            .inspect_err(|error| {
                sage_acp_runtime::log_prompt_failed(
                    "service.runtime_owner",
                    started,
                    error,
                    owner.runtime_epoch,
                );
            })
            .map_err(map_slot_error)
            .map_err(sage_acp_core::PromptSendError::not_started)?;
        match host.send(intent) {
            Ok(outcome) => Ok(outcome),
            Err(failure) if failure.error == sage_acp_runtime::HostError::SignInRequired => {
                self.settle_refused_prompt(owner, host, &failure.error);
                Err(sage_acp_core::PromptSendError::unknown(
                    CodexSessionError::SignInRequired,
                ))
            }
            Err(failure)
                if matches!(
                    failure.error,
                    sage_acp_runtime::HostError::Intent
                        | sage_acp_runtime::HostError::RecoveryRequired
                        | sage_acp_runtime::HostError::DeliveryUnknown
                ) && self.host_failed_closed(&host) =>
            {
                self.settle_refused_prompt(owner, host, &failure.error);
                Err(failure.map(|error| match map_host_error(error) {
                    CodexSessionError::Intent => CodexSessionError::Recovery,
                    error => error,
                }))
            }
            Err(failure) => {
                sage_acp_runtime::log_prompt_failed(
                    "service.host_send",
                    started,
                    &failure.error,
                    (
                        "slot_error",
                        self.runtime.for_owner(&owner).err(),
                        "lifecycle",
                        host.lifecycle.load(std::sync::atomic::Ordering::Acquire),
                    ),
                );
                Err(failure.map(|error| {
                    self.retain_live_host_error(
                        owner,
                        host,
                        LiveHostRecoveryPhase::SendEffect,
                        error,
                    )
                }))
            }
        }
    }
}
