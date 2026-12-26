use std::collections::BTreeMap;

use sage_acp_core::{
    AdapterEgress, AdapterRuntimeError, EgressResolution, EgressToken, OrAdapterError,
};
use sage_acp_protocol::{
    contract::SageServerRequestId, intent::ExternalId, permissions::PermissionDecision,
};
use serde_json::json;

use super::{
    PendingRequest, PermissionIntent, PermissionReply, PermissionState, StandardAcpRuntime, answer,
    ingress::permission_egress,
};

impl StandardAcpRuntime {
    pub(super) fn resolve_permission_command(
        &mut self,
        request_id: SageServerRequestId,
        decision: PermissionDecision,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if let Some(asked) = self.elicitations.get_mut(request_id.as_str()) {
            return asked.resolve(request_id.as_str(), &decision);
        }
        let record = self
            .awaited_permission(&request_id)
            .or_later_permission_miss()?;
        let reply = match decision {
            PermissionDecision::AllowOnce => PermissionReply::AllowOnce,
            PermissionDecision::AllowAlways(_) => PermissionReply::AllowAlways,
            PermissionDecision::Deny(_) => PermissionReply::Deny,
            PermissionDecision::Ask => return Err(AdapterRuntimeError::Operation),
            PermissionDecision::Answer(_) => return Err(AdapterRuntimeError::UnsupportedCommand),
        };
        let option_id = record.option_id(reply);
        if reply != PermissionReply::Deny && option_id.is_none() {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
        let egress = permission_egress(
            &permission_request_id(&request_id)?,
            &record.wire_id,
            reply,
            false,
            option_id,
        )?;
        record.reply = reply;
        Ok(egress)
    }

    pub(super) fn cancel_pending_permission(
        &mut self,
        request_id: &SageServerRequestId,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if let Some(asked) = self.elicitations.get_mut(request_id.as_str()) {
            return asked.cancel(request_id.as_str());
        }
        let record = self
            .awaited_permission(request_id)
            .ok_or(AdapterRuntimeError::UnsupportedCommand)?;
        let egress = answer(
            &record.wire_id,
            Ok(json!({"outcome": {"outcome": "cancelled"}})),
            EgressToken::permission_cancel(permission_request_id(request_id)?),
        )?;
        record.reply = PermissionReply::Deny;
        Ok(egress)
    }

    fn awaited_permission(
        &mut self,
        request_id: &SageServerRequestId,
    ) -> Option<&mut PermissionIntent> {
        self.permissions
            .get_mut(request_id.as_str())
            .filter(|record| {
                record.reply == PermissionReply::AwaitUser
                    && record.state == PermissionState::Pending
            })
    }

    pub(super) fn commit_mandatory_egress_inner(
        &mut self,
        token: &EgressToken,
    ) -> Result<(), AdapterRuntimeError> {
        let (request_id, replay) = refused_request(token).or_egress_intent()?;
        if !replay && let Some(asked) = self.elicitations.get_mut(request_id) {
            return asked.settle(None);
        }
        self.commit_permission_deny(request_id, replay)
    }

    fn commit_permission_deny(
        &mut self,
        request_id: &str,
        replay: bool,
    ) -> Result<(), AdapterRuntimeError> {
        let record = refused_permission(&mut self.permissions, request_id)?;
        if replay {
            return (record.state == PermissionState::Written)
                .then_some(())
                .or_teardown();
        }
        if record.state == PermissionState::Pending {
            let active = self.active.as_mut().or_teardown()?;
            let event = active
                .translator
                .permission_decline_committed(&record.translator_id)
                .or_teardown()?;
            self.deferred.push(event);
            record.state = PermissionState::Committed;
        }
        Ok(())
    }

    pub(super) fn resolve_egress_inner(
        &mut self,
        token: EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        if token.is_reply() {
            if resolution == EgressResolution::DeliveryUnknown {
                self.delivery_unknown = Some(0);
                return Err(AdapterRuntimeError::ReplyUndeliverable);
            }
            if resolution.is_unsent() {
                tracing::warn!(
                    reply_kind = token.reply_kind().map_or("unknown", |kind| kind.as_str()),
                    ?resolution,
                    "ACP harness reply was not sent; leaving process-exit path to settle"
                );
            }
            return Ok(());
        }
        let refused = refused_request(&token);
        if let Some(request_id) = refused
            .filter(|(_, replay)| !replay)
            .map(|(id, _)| id)
            .or_else(|| token.allow_request())
            && let Some(asked) = self.elicitations.get_mut(request_id)
        {
            return asked.settle(Some(resolution));
        }
        if let Some((request_id, replay)) = refused {
            return self.settle_deny_egress(request_id, replay, resolution);
        }
        if let Some(request_id) = token.allow_request() {
            return self.settle_allow_egress(request_id, resolution);
        }
        if token.is_notification() {
            if resolution == EgressResolution::DeliveryUnknown {
                self.delivery_unknown = Some(0);
            }
            return Ok(());
        }
        let id = token.request_id().or_egress_intent()?;
        if self.title_read_write(id, resolution) || self.native_read_write(id, resolution) {
            return Ok(());
        }
        if !self.pending.contains_key(&id) || self.delivery_unknown.is_some() {
            return Err(AdapterRuntimeError::EgressIntent);
        }
        if resolution.is_unsent() {
            let pending = self.pending.remove(&id).or_egress_intent()?;
            match pending {
                PendingRequest::Prompt => self.rollback_prompt(id)?,
                PendingRequest::SetMode => self.pending_prompt = None,
                PendingRequest::SetConfigOption { .. } | PendingRequest::SetConfigMode { .. } => {
                    self.config_pending = false;
                }
                PendingRequest::CloseSession => self.close_pending = false,
                _ => {}
            }
        } else if resolution == EgressResolution::Written {
            if let Some(turn) = self.turn_mut().filter(|turn| turn.request_id == id) {
                turn.prompt_written = true;
            }
        } else if resolution == EgressResolution::DeliveryUnknown {
            self.delivery_unknown = Some(id);
        }
        Ok(())
    }

    fn settle_deny_egress(
        &mut self,
        request_id: &str,
        replay: bool,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        let record = refused_permission(&mut self.permissions, request_id)?;
        if replay {
            return (record.state == PermissionState::Written
                && resolution == EgressResolution::Written)
                .then_some(())
                .or_teardown();
        }
        record.state = match (record.state, resolution) {
            (PermissionState::Committed | PermissionState::Queued, EgressResolution::Queued) => {
                PermissionState::Queued
            }
            (PermissionState::Committed | PermissionState::Queued, EgressResolution::Written) => {
                PermissionState::Written
            }
            _ => return Err(AdapterRuntimeError::MandatoryDenyTeardown),
        };
        Ok(())
    }

    fn settle_allow_egress(
        &mut self,
        request_id: &str,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        let record = self
            .permissions
            .get_mut(request_id)
            .filter(|record| record.allowed())
            .or_egress_intent()?;
        record.state = match (record.state, resolution) {
            (PermissionState::Committed, _) => return Err(AdapterRuntimeError::EgressIntent),
            (PermissionState::Written, EgressResolution::Queued)
            | (_, EgressResolution::Written) => PermissionState::Written,
            (_, EgressResolution::Queued) => PermissionState::Queued,
            _ => return Err(AdapterRuntimeError::EgressIntent),
        };
        if resolution == EgressResolution::Written
            && let Some(active) = self.active.as_mut()
        {
            active
                .translator
                .permission_allow_settled(&record.translator_id);
        }
        Ok(())
    }
}

fn permission_request_id(id: &SageServerRequestId) -> Result<ExternalId, AdapterRuntimeError> {
    ExternalId::new("permissionRequest", id.as_str()).or_later_permission_miss()
}

fn refused_request(token: &EgressToken) -> Option<(&str, bool)> {
    let cancelled = token.cancelled_permission_request();
    token.deny_request().or(cancelled.map(|id| (id, false)))
}

fn refused_permission<'a>(
    permissions: &'a mut BTreeMap<String, PermissionIntent>,
    request_id: &str,
) -> Result<&'a mut PermissionIntent, AdapterRuntimeError> {
    permissions
        .get_mut(request_id)
        .filter(|record| record.reply == PermissionReply::Deny)
        .or_teardown()
}
