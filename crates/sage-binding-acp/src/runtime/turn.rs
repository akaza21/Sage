use serde_json::json;

use sage_acp_core::{
    AdapterBatch, AdapterEgress, AdapterRuntimeError, EgressToken, OrAdapterError,
};
use sage_acp_protocol::{access_mode::SessionAccessMode, contract::RequiredText};

use super::{
    DeferredPrompt, PendingRequest, StandardAcpRuntime, TurnIntent, config::mode_change,
    map_translation, outbound, sending,
};

impl StandardAcpRuntime {
    pub(super) fn prompt(
        &mut self,
        prompt: sage_acp_core::Prompt,
        client_message_id: RequiredText<512>,
        access_mode: SessionAccessMode,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if let Some(revision) = prompt.command_revision {
            self.active
                .as_ref()
                .or_operation()?
                .commands
                .validate(revision, prompt.as_str())?;
        }
        self.require(|offers| offers.prompt)?;
        if self.delivery_unknown.is_some() {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
        let is_slash_command = is_leading_slash_for_session(
            &prompt,
            self.active.as_ref().map(|active| &active.commands),
        );
        let wire_text = if is_slash_command {
            prompt.display_text()
        } else {
            prompt.as_str()
        };
        let blocks =
            sage_acp_core::prompt_blocks_with_text(&prompt, wire_text, self.capabilities.as_ref())
                .map_err(|_| AdapterRuntimeError::UnsupportedCommand)?;
        if self.close_pending {
            return Err(AdapterRuntimeError::Operation);
        }
        let id = self.next_id();
        let external_id = self.turn_external_id("prompt", id).or_operation()?;
        let active = self.active.as_mut().or_operation()?;
        if active.turn.is_some() {
            return Err(AdapterRuntimeError::Operation);
        }
        active.coalescer.clear();
        active
            .translator
            .begin_prompt(&id.to_string())
            .map_err(map_translation)?;
        active.turn = Some(TurnIntent {
            external_id,
            client_message_id,
            request_id: id,
            access_mode,
            prompt_written: false,
            cancel_deferred: false,
            tool_paths: Default::default(),
            plan_file: None,
        });
        let params = json!({"sessionId": active.external_id.as_str(), "prompt": blocks});
        let egress = self.request(PendingRequest::Prompt, "session/prompt", params);
        if egress.is_err() {
            self.rollback_prompt(id)?;
        }
        egress
    }

    pub(super) fn prompt_with_mode(
        &mut self,
        prompt: sage_acp_core::Prompt,
        client_message_id: RequiredText<512>,
        access_mode: SessionAccessMode,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.config_hydrating = false;
        let target_mode = if self.profile.mode_governed_access {
            if self.profile.full_access_arg.is_some()
                && self.full_access != (access_mode == SessionAccessMode::FullAccess)
            {
                return Err(AdapterRuntimeError::UnsupportedCommand);
            }
            let mode = sage_acp_core::session_mode(self.profile.binding_id, access_mode)
                .ok_or(AdapterRuntimeError::UnsupportedCommand)?;
            Some(mode)
        } else {
            if !matches!(
                access_mode,
                SessionAccessMode::ReadOnly
                    | SessionAccessMode::Ask
                    | SessionAccessMode::WorkspaceWrite
            ) {
                return Err(AdapterRuntimeError::UnsupportedCommand);
            }
            self.profile.session_mode
        };
        let Some(mode_id) = target_mode else {
            return self.prompt(prompt, client_message_id, access_mode);
        };
        if !self
            .available_modes
            .iter()
            .any(|available| available == mode_id)
            || self.pending_prompt.is_some()
        {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
        if self.current_mode_id.as_deref() == Some(mode_id) {
            return self.prompt(prompt, client_message_id, access_mode);
        }
        let active = self.active.as_ref().or_operation()?;
        if active.turn.is_some() || self.close_pending || self.config_pending {
            return Err(AdapterRuntimeError::Operation);
        }
        let config = self
            .session_config
            .as_ref()
            .filter(|_| self.profile.capability_ceiling.dynamic_config);
        let (method, params) = mode_change(active.external_id.as_str(), config, mode_id);
        let request_id = self.next_id();
        let egress = self.request(PendingRequest::SetMode, method, params)?;
        self.pending_prompt = Some(DeferredPrompt {
            prompt,
            client_message_id,
            mode_id: mode_id.to_owned(),
            request_id,
            cancelled: false,
            access_mode,
        });
        Ok(egress)
    }

    pub(super) fn cancel(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.require(|offers| offers.cancel)?;
        let active = self.active.as_ref().or_operation()?;
        if active.turn.is_none() && self.pending_prompt.is_none() {
            return Err(AdapterRuntimeError::Operation);
        }
        if let Some(deferred) = self.pending_prompt.as_mut() {
            deferred.cancelled = true;
        }
        let frame = outbound(json!({
            "jsonrpc": "2.0",
            "method": "session/cancel",
            "params": {"sessionId": active.external_id.as_str()}
        }))?;
        Ok(AdapterEgress::new(
            frame,
            EgressToken::cancel_notification(),
        ))
    }

    pub(super) fn close_session(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.require(|offers| offers.close_session)?;
        if self.close_pending {
            return Err(AdapterRuntimeError::Operation);
        }
        let active = self.active.as_ref().or_operation()?;
        let params = json!({"sessionId": active.external_id.as_str()});
        let egress = self.request(PendingRequest::CloseSession, "session/close", params)?;
        if let Some(deferred) = self.pending_prompt.as_mut() {
            deferred.cancelled = true;
        }
        self.close_pending = true;
        Ok(egress)
    }

    pub(super) fn defer_cancel_turn(&mut self) -> bool {
        if let Some(deferred) = self.pending_prompt.as_mut() {
            deferred.cancelled = true;
            return true;
        }
        let unsent = self.turn_mut().filter(|turn| !turn.prompt_written);
        unsent.map(|turn| turn.cancel_deferred = true).is_some()
    }

    pub(super) fn flush_deferred_cancel(
        &mut self,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        let Some(turn) = self
            .turn_mut()
            .filter(|turn| turn.prompt_written && turn.cancel_deferred)
        else {
            return Ok(None);
        };
        turn.cancel_deferred = false;
        sending(self.cancel()?).map(Some)
    }

    pub(super) fn rollback_prompt(&mut self, request_id: u64) -> Result<(), AdapterRuntimeError> {
        let active = self.active.as_mut().or_egress_intent()?;
        if active.turn.as_ref().map(|turn| turn.request_id) != Some(request_id) {
            return Err(AdapterRuntimeError::EgressIntent);
        }
        active
            .translator
            .reject_prompt(&request_id.to_string())
            .map_err(map_translation)?;
        active.turn = None;
        Ok(())
    }
}

fn is_leading_slash_for_session(
    prompt: &sage_acp_core::Prompt,
    commands: Option<&std::sync::Arc<sage_acp_core::CommandState>>,
) -> bool {
    if sage_acp_core::is_leading_slash_command(prompt) {
        return true;
    }
    let Some(name) = prompt
        .display_text()
        .trim_start()
        .strip_prefix('/')
        .and_then(|rest| rest.split_whitespace().next())
    else {
        return false;
    };
    commands.is_some_and(|state| state.has(name))
}
