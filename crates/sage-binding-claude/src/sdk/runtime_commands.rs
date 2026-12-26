use sage_acp_protocol::{
    contract::{RequiredText, SageServerRequestId},
    intent::ExternalId,
    permissions::PermissionDecision,
};

use super::super::{
    CLAUDE_SDK_BINDING_ID,
    bridge::{ANSWER, BridgeCommand, BridgeError},
    runtime_translate::permissions::{DenialRecord, DenialState, PermissionReply},
};
use super::{ActiveTurn, ClaudeSdkRuntime, InflightOutcome};
use crate::option_target_mode;
use sage_acp_core::{
    AdapterCommand, AdapterEgress, AdapterRuntimeError, EgressToken, OrAdapterError, session_mode,
};

impl ClaudeSdkRuntime {
    pub(super) fn command_inner(
        &mut self,
        command: AdapterCommand,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.delivery_unknown {
            return Err(AdapterRuntimeError::Operation);
        }
        match command {
            AdapterCommand::Steer { prompt, .. } => {
                let bridge = self.bridge.as_mut().or_operation()?;
                self.steering.egress(bridge, &prompt)
            }
            AdapterCommand::Initialize => self.start_initialize(),
            AdapterCommand::ModelPage { .. }
            | AdapterCommand::LoadSession { .. }
            | AdapterCommand::CloseSession => Err(AdapterRuntimeError::UnsupportedCommand),
            AdapterCommand::NewSession { native_root, .. } => {
                self.require_capability(|value| value.new_session)?;
                self.start_session(native_root, None)
            }
            AdapterCommand::ResumeSession {
                external_session_id,
                native_root,
                ..
            } => {
                self.require_capability(|value| value.resume_session)?;
                self.start_session(native_root, Some(external_session_id))
            }
            AdapterCommand::Prompt {
                prompt,
                client_message_id,
                access_mode,
            } => self.start_prompt(prompt, client_message_id, access_mode),
            AdapterCommand::Cancel => {
                self.require_capability(|value| value.cancel)?;
                if !self.has_open_turn() {
                    return Err(AdapterRuntimeError::Operation);
                }
                self.cancel_egress()
            }
            AdapterCommand::ResolvePermission {
                request_id,
                decision,
            } => self.resolve_permission(request_id, decision),
        }
    }

    fn start_initialize(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.capabilities.is_some()
            || self
                .sent
                .iter()
                .any(|entry| matches!(entry.outcome, InflightOutcome::Initialize))
        {
            return Err(AdapterRuntimeError::Operation);
        }
        self.send_request(BridgeCommand::Initialize, InflightOutcome::Initialize)
    }

    fn send_request(
        &mut self,
        command: BridgeCommand,
        outcome: InflightOutcome,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let sdk = self.bridge()?.outbound(command).or_operation()?;
        self.request(&sdk, outcome)
    }

    fn start_session(
        &mut self,
        native_root: String,
        expected_id: Option<ExternalId>,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.active.is_some() || self.pending_session_open.is_some() {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
        RequiredText::<16_384>::new("nativeRoot", native_root).or_operation()?;
        let egress = self.send_request(BridgeCommand::StartSession, InflightOutcome::Session)?;
        self.pending_session_open = Some(expected_id);
        Ok(egress)
    }

    fn start_prompt(
        &mut self,
        prompt: sage_acp_core::Prompt,
        client_message_id: RequiredText<512>,
        access_mode: sage_acp_protocol::access_mode::SessionAccessMode,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.require_capability(|value| value.prompt)?;
        let native_mode = session_mode(CLAUDE_SDK_BINDING_ID, access_mode).or_operation()?;
        let active = self.active.as_ref().or_operation()?;
        if active.turn.is_some() || !active.config.in_mode(native_mode) {
            return Err(AdapterRuntimeError::Operation);
        }
        let turn = self.next_turn(client_message_id, native_mode)?;
        let bridge = self.bridge.as_mut().or_operation()?;
        let sdk = bridge
            .outbound(BridgeCommand::Prompt {
                client_request_id: turn.client_request_id.clone(),
                prompt: &prompt,
                capabilities: self.capabilities.as_ref(),
                message_id: Some(turn.client_message_id.as_str()),
            })
            .map_err(|_| AdapterRuntimeError::UnsupportedCommand)?;
        let prev_mode = self.selected_mode;
        let egress = self.request(&sdk, InflightOutcome::Prompt { prev_mode })?;
        self.selected_mode = Some(native_mode);
        self.sanctioned_mode = None;
        self.open_turn(turn)?;
        Ok(egress)
    }

    pub(super) fn next_turn(
        &self,
        client_message_id: RequiredText<512>,
        native_mode: &'static str,
    ) -> Result<ActiveTurn, AdapterRuntimeError> {
        let seq = self.next_turn_seq.checked_add(1).or_operation()?;
        Ok(ActiveTurn {
            client_request_id: seq.to_string(),
            external_turn_id: ExternalId::new("externalTurnId", format!("prompt-{seq}"))
                .or_operation()?,
            client_message_id,
            native_mode,
        })
    }

    pub(super) fn open_turn(&mut self, turn: ActiveTurn) -> Result<(), AdapterRuntimeError> {
        let active = self.active.as_mut().or_operation()?;
        self.next_turn_seq += 1;
        self.translator.start_over(Some(&turn.client_request_id));
        active.turn = Some(turn);
        Ok(())
    }

    fn resolve_permission(
        &mut self,
        request_id: SageServerRequestId,
        decision: PermissionDecision,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let record = self.pending_ask(&request_id).or_later_permission_miss()?;
        let (reply, chosen) = match &decision {
            PermissionDecision::Ask => return Err(AdapterRuntimeError::Operation),
            PermissionDecision::AllowOnce => (PermissionReply::AllowOnce, Some(record.once)),
            PermissionDecision::AllowAlways(scope) => {
                let id = record.always_id(scope.as_ref().map(|scope| scope.as_str()));
                (
                    PermissionReply::AllowAlways,
                    Some(id.or_operation()?.as_str()),
                )
            }
            PermissionDecision::Answer(_) if record.once == ANSWER => {
                (PermissionReply::AllowOnce, None)
            }
            PermissionDecision::Answer(_) => return Err(AdapterRuntimeError::UnsupportedCommand),
            PermissionDecision::Deny(_) => (PermissionReply::Deny, None),
        };
        let sanctioned = chosen.and_then(option_target_mode);
        let external =
            ExternalId::new("permissionRequest", request_id.as_str()).or_later_permission_miss()?;
        let token = if decision.resolves_allowed() {
            EgressToken::permission_allow(external)
        } else {
            EgressToken::mandatory_deny(external, false)
        };
        let sdk = self
            .bridge()?
            .outbound(BridgeCommand::ResolvePermission {
                wire_id: request_id.as_str(),
                decision: &decision,
            })
            .map_err(|error| match error {
                BridgeError::Unsupported => AdapterRuntimeError::UnsupportedCommand,
                _ => AdapterRuntimeError::Frame,
            })?;
        let egress = self.egress(&sdk, token, InflightOutcome::Other)?;
        if let Some(record) = self.translator.denials.get_mut(request_id.as_str()) {
            record.reply = reply;
        }
        if self.has_open_turn() {
            self.sanctioned_mode = sanctioned.or(self.sanctioned_mode);
        }
        Ok(egress)
    }

    fn pending_ask(&self, request_id: &SageServerRequestId) -> Option<&DenialRecord> {
        self.translator
            .denials
            .get(request_id.as_str())
            .filter(|record| record.state == DenialState::Pending)
    }

    pub(super) fn cancel_permission_inner(
        &mut self,
        request_id: &SageServerRequestId,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.pending_ask(request_id)
            .ok_or(AdapterRuntimeError::PermissionIntent)?;
        let external = ExternalId::new("permissionRequest", request_id.as_str())
            .map_err(|_| AdapterRuntimeError::PermissionIntent)?;
        let sdk = self
            .bridge()?
            .outbound(BridgeCommand::CancelPermission {
                wire_id: request_id.as_str(),
            })
            .map_err(|_| AdapterRuntimeError::PermissionIntent)?;
        let token = EgressToken::permission_cancel(external);
        self.egress(&sdk, token, InflightOutcome::Other)
            .or_teardown()
    }
}
