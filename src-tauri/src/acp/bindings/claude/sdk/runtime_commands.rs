use sage_acp_protocol::{
    contract::RequiredText, intent::ExternalId, permissions::PermissionDecision,
};

use super::super::{
    CLAUDE_SDK_BINDING_ID,
    bridge::{BridgeCommand, BridgeError},
    runtime_translate::{
        permissions::{DenialState, PermissionReply},
        select_allow_always_id,
    },
};
use super::{ActiveTurn, ClaudeSdkRuntime, InflightOutcome, SdkBridge, sdk_frame};
use crate::acp::{
    bindings::{
        access_policy::session_mode,
        adapter::{AdapterCommand, AdapterEgress, AdapterRuntimeError, EgressToken},
    },
    runtime::later_permission::resolve_later_permission,
};

impl ClaudeSdkRuntime {
    pub(super) fn command_inner(
        &mut self,
        command: AdapterCommand,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.delivery_unknown.is_some() {
            return Err(AdapterRuntimeError::Operation);
        }
        match command {
            AdapterCommand::Steer { prompt, .. } => {
                let bridge = self.bridge.as_mut().ok_or(AdapterRuntimeError::Operation)?;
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
                let sdk = self
                    .bridge()?
                    .outbound(BridgeCommand::Cancel)
                    .map_err(|_| AdapterRuntimeError::Operation)?;
                let sent = SdkBridge::sent(&sdk).ok_or(AdapterRuntimeError::Frame)?;
                let frame = match sdk_frame(&sdk) {
                    Ok(frame) => frame,
                    Err(error) => {
                        self.bridge()?.undo(&sent);
                        return Err(error);
                    }
                };
                let token = EgressToken::cancel_notification();
                self.push_inflight(token.clone(), sent, InflightOutcome::Cancel);
                Ok(AdapterEgress::new(frame, token))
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
        let sdk = self
            .bridge()?
            .outbound(BridgeCommand::Initialize)
            .map_err(|_| AdapterRuntimeError::Operation)?;
        let sent = SdkBridge::sent(&sdk).ok_or(AdapterRuntimeError::Frame)?;
        let frame = match sdk_frame(&sdk) {
            Ok(frame) => frame,
            Err(error) => {
                self.bridge()?.undo(&sent);
                return Err(error);
            }
        };
        let id = self.reserve_request_id()?;
        let token = EgressToken::request(id);
        self.push_inflight(token.clone(), sent, InflightOutcome::Initialize);
        Ok(AdapterEgress::new(frame, token))
    }

    fn start_session(
        &mut self,
        native_root: String,
        expected_id: Option<ExternalId>,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.active.is_some() || self.pending_session_open.is_some() {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
        RequiredText::<16_384>::new("nativeRoot", native_root)
            .map_err(|_| AdapterRuntimeError::Operation)?;
        let sdk = self
            .bridge()?
            .outbound(BridgeCommand::StartSession)
            .map_err(|_| AdapterRuntimeError::Operation)?;
        let sent = SdkBridge::sent(&sdk).ok_or(AdapterRuntimeError::Frame)?;
        let frame = match sdk_frame(&sdk) {
            Ok(frame) => frame,
            Err(error) => {
                self.bridge()?.undo(&sent);
                return Err(error);
            }
        };
        let id = self.reserve_request_id()?;
        let token = EgressToken::request(id);
        self.pending_session_open = Some(expected_id);
        self.push_inflight(token.clone(), sent, InflightOutcome::Session);
        Ok(AdapterEgress::new(frame, token))
    }

    fn start_prompt(
        &mut self,
        prompt: crate::acp::transcript_quote::Prompt,
        client_message_id: RequiredText<512>,
        access_mode: sage_acp_protocol::access_mode::SessionAccessMode,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.require_capability(|value| value.prompt)?;
        let native_mode = session_mode(CLAUDE_SDK_BINDING_ID, access_mode)
            .ok_or(AdapterRuntimeError::Operation)?;
        let active = self.active.as_ref().ok_or(AdapterRuntimeError::Operation)?;
        if active.turn.is_some() || !active.config.in_mode(native_mode) {
            return Err(AdapterRuntimeError::Operation);
        }
        let seq = self
            .next_turn_seq
            .checked_add(1)
            .ok_or(AdapterRuntimeError::Operation)?;
        let client_request_id = seq.to_string();
        let external_turn_id = ExternalId::new("externalTurnId", format!("prompt-{seq}"))
            .map_err(|_| AdapterRuntimeError::Operation)?;
        let capabilities = self.capabilities.clone();
        let sdk = self
            .bridge
            .as_mut()
            .ok_or(AdapterRuntimeError::Operation)?
            .outbound(BridgeCommand::Prompt {
                client_request_id: client_request_id.clone(),
                prompt: &prompt,
                capabilities: capabilities.as_ref(),
                message_id: Some(client_message_id.as_str()),
            })
            .map_err(|_| AdapterRuntimeError::UnsupportedCommand)?;
        let sent = SdkBridge::sent(&sdk).ok_or(AdapterRuntimeError::Frame)?;
        let frame = match sdk_frame(&sdk) {
            Ok(frame) => frame,
            Err(error) => {
                self.bridge()?.undo(&sent);
                return Err(error);
            }
        };
        let id = match self.reserve_request_id() {
            Ok(id) => id,
            Err(error) => {
                self.bridge()?.undo(&sent);
                return Err(error);
            }
        };
        self.next_turn_seq = seq;
        self.translator.begin_prompt(&client_request_id);
        let prev_mode = self.selected_mode;
        self.selected_mode = Some(native_mode);
        let active = self.active.as_mut().ok_or(AdapterRuntimeError::Operation)?;
        active.turn = Some(ActiveTurn {
            client_request_id,
            external_turn_id,
            client_message_id,
            cancel_written: false,
            native_mode,
            sanctioned_mode: None,
        });
        let token = EgressToken::request(id);
        self.push_inflight(token.clone(), sent, InflightOutcome::Prompt { prev_mode });
        Ok(AdapterEgress::new(frame, token))
    }

    fn resolve_permission(
        &mut self,
        request_id: sage_acp_protocol::contract::SageServerRequestId,
        decision: PermissionDecision,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let (allow_once, allow_always_match) = {
            let record = self
                .denials
                .get(request_id.as_str())
                .ok_or(AdapterRuntimeError::LaterPermissionMiss)?;
            if record.state != DenialState::Pending {
                return Err(AdapterRuntimeError::LaterPermissionMiss);
            }
            (
                record.allow_once_option_id.clone(),
                select_allow_always_id(record, &decision),
            )
        };
        if matches!(decision, PermissionDecision::Ask) {
            let _ = resolve_later_permission(&request_id, &decision, None)
                .map_err(|_| AdapterRuntimeError::LaterPermissionMiss)?;
            return Err(AdapterRuntimeError::Operation);
        }
        let external = ExternalId::new("permissionRequest", request_id.as_str())
            .map_err(|_| AdapterRuntimeError::LaterPermissionMiss)?;
        let (reply_kind, chosen, token) = match decision {
            PermissionDecision::Ask => unreachable!(),
            PermissionDecision::AllowOnce => {
                let option_id = allow_once.ok_or(AdapterRuntimeError::Operation)?;
                (
                    PermissionReply::AllowOnce,
                    Some(option_id),
                    EgressToken::permission_allow(external),
                )
            }
            PermissionDecision::AllowAlways(_) => {
                let option_id = allow_always_match.ok_or(AdapterRuntimeError::Operation)?;
                (
                    PermissionReply::AllowAlways,
                    Some(option_id),
                    EgressToken::permission_allow(external),
                )
            }
            PermissionDecision::Answer(_) => {
                if allow_once.as_deref() != Some("answer") {
                    return Err(AdapterRuntimeError::UnsupportedCommand);
                }
                (
                    PermissionReply::AllowOnce,
                    None,
                    EgressToken::permission_allow(external),
                )
            }
            PermissionDecision::Deny(_) => (
                PermissionReply::Deny,
                None,
                EgressToken::mandatory_deny(external, false),
            ),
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
        let sent = SdkBridge::sent(&sdk).ok_or(AdapterRuntimeError::Frame)?;
        let frame = match sdk_frame(&sdk) {
            Ok(frame) => frame,
            Err(error) => {
                self.bridge()?.undo(&sent);
                return Err(error);
            }
        };
        if let Some(record) = self.denials.get_mut(request_id.as_str()) {
            record.reply = reply_kind;
        }
        if let Some(option_id) = chosen {
            self.sanction_option(&option_id);
        }
        let egress = AdapterEgress::new(frame, token.clone());
        let wrapped = resolve_later_permission(&request_id, &decision, Some(egress))
            .map_err(|_| AdapterRuntimeError::LaterPermissionMiss)?
            .ok_or(AdapterRuntimeError::LaterPermissionMiss)?;
        self.push_inflight(token, sent, InflightOutcome::Other);
        Ok(wrapped)
    }

    pub(super) fn cancel_permission_inner(
        &mut self,
        request_id: &sage_acp_protocol::contract::SageServerRequestId,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let pending = self
            .denials
            .get(request_id.as_str())
            .is_some_and(|record| record.state == DenialState::Pending);
        if !pending {
            return Err(AdapterRuntimeError::PermissionIntent);
        }
        let external = ExternalId::new("permissionRequest", request_id.as_str())
            .map_err(|_| AdapterRuntimeError::PermissionIntent)?;
        let sdk = self
            .bridge()?
            .outbound(BridgeCommand::CancelPermission {
                wire_id: request_id.as_str(),
            })
            .map_err(|_| AdapterRuntimeError::PermissionIntent)?;
        let sent = SdkBridge::sent(&sdk).ok_or(AdapterRuntimeError::MandatoryDenyTeardown)?;
        let frame = match sdk_frame(&sdk) {
            Ok(frame) => frame,
            Err(_) => {
                self.bridge()?.undo(&sent);
                return Err(AdapterRuntimeError::MandatoryDenyTeardown);
            }
        };
        let token = EgressToken::permission_cancel(external);
        self.push_inflight(token.clone(), sent, InflightOutcome::Other);
        Ok(AdapterEgress::new(frame, token))
    }
}
