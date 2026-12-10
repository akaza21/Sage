use sage_acp_core::{AdapterEgress, AdapterRuntimeError, EgressResolution, EgressToken};
use sage_acp_protocol::{
    contract::SageServerRequestId, intent::ExternalId, permissions::PermissionDecision,
};

use super::{
    PendingRequest, PermissionReply, PermissionState, StandardAcpRuntime,
    ingress::permission_egress, map_translation,
};

impl StandardAcpRuntime {
    pub(super) fn resolve_permission_command(
        &mut self,
        request_id: SageServerRequestId,
        decision: PermissionDecision,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if let Some(result) = self.resolve_elicitation(request_id.as_str(), &decision) {
            return result;
        }
        let record = self
            .permissions
            .get_mut(request_id.as_str())
            .filter(|record| {
                record.reply == PermissionReply::AwaitUser
                    && record.state == PermissionState::Pending
            })
            .ok_or(AdapterRuntimeError::LaterPermissionMiss)?;
        let reply = match decision {
            PermissionDecision::AllowOnce => {
                if record.allow_once_option_id.is_none() {
                    return Err(AdapterRuntimeError::UnsupportedCommand);
                }
                PermissionReply::AllowOnce
            }
            PermissionDecision::AllowAlways(_) => {
                if record.allow_always_option_id.is_none() {
                    return Err(AdapterRuntimeError::UnsupportedCommand);
                }
                PermissionReply::AllowAlways
            }
            PermissionDecision::Deny(_) => PermissionReply::Deny,
            PermissionDecision::Ask => return Err(AdapterRuntimeError::Operation),
            PermissionDecision::Answer(_) => return Err(AdapterRuntimeError::UnsupportedCommand),
        };
        let external = ExternalId::new("permissionRequest", request_id.as_str())
            .map_err(|_| AdapterRuntimeError::LaterPermissionMiss)?;
        let egress = permission_egress(
            &external,
            &record.wire_id,
            reply,
            false,
            match reply {
                PermissionReply::AllowAlways => record.allow_always_option_id.as_deref(),
                _ => record.allow_once_option_id.as_deref(),
            },
        )?;
        record.reply = reply;
        Ok(egress)
    }

    pub(super) fn cancel_pending_permission(
        &mut self,
        request_id: &SageServerRequestId,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let record = self
            .permissions
            .get_mut(request_id.as_str())
            .filter(|record| {
                record.reply == PermissionReply::AwaitUser
                    && record.state == PermissionState::Pending
            })
            .ok_or(AdapterRuntimeError::UnsupportedCommand)?;
        let external = ExternalId::new("permissionRequest", request_id.as_str())
            .map_err(|_| AdapterRuntimeError::LaterPermissionMiss)?;
        let egress = AdapterEgress::new(
            super::outbound(serde_json::json!({
                "jsonrpc": "2.0",
                "id": record.wire_id,
                "result": {"outcome": {"outcome": "cancelled"}}
            }))?,
            EgressToken::permission_cancel(external),
        );
        record.reply = PermissionReply::Deny;
        Ok(egress)
    }

    pub(super) fn commit_mandatory_egress_inner(
        &mut self,
        token: &EgressToken,
    ) -> Result<(), AdapterRuntimeError> {
        if let Some(request_id) = token.cancelled_permission_request() {
            if let Some(result) = self.settle_elicitation(request_id, None) {
                return result;
            }
            return self.commit_permission_deny(request_id, false);
        }
        let (request_id, replay) = token
            .deny_request()
            .ok_or(AdapterRuntimeError::EgressIntent)?;
        if !replay && let Some(result) = self.settle_elicitation(request_id, None) {
            return result;
        }
        self.commit_permission_deny(request_id, replay)
    }

    fn commit_permission_deny(
        &mut self,
        request_id: &str,
        replay: bool,
    ) -> Result<(), AdapterRuntimeError> {
        let record = self
            .permissions
            .get_mut(request_id)
            .filter(|record| record.reply == PermissionReply::Deny)
            .ok_or(AdapterRuntimeError::MandatoryDenyTeardown)?;
        if replay {
            return (record.state == PermissionState::Written)
                .then_some(())
                .ok_or(AdapterRuntimeError::MandatoryDenyTeardown);
        }
        if record.state == PermissionState::Pending {
            let active = self
                .active
                .as_mut()
                .ok_or(AdapterRuntimeError::MandatoryDenyTeardown)?;
            let event = active
                .translator
                .permission_decline_committed(&record.translator_id)
                .map_err(|_| AdapterRuntimeError::MandatoryDenyTeardown)?;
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
            let reply_kind = token
                .reply_kind()
                .map(|kind| kind.as_str())
                .unwrap_or("unknown");
            return match resolution {
                EgressResolution::Queued | EgressResolution::Written => Ok(()),
                EgressResolution::WriteZeroBytes => {
                    tracing::warn!(
                        reply_kind,
                        "ACP harness reply write returned zero bytes; leaving process-exit path to settle"
                    );
                    Ok(())
                }
                EgressResolution::QueueRejected => {
                    tracing::warn!(
                        reply_kind,
                        "ACP harness reply queue rejected; returning non-mandatory backpressure"
                    );
                    Ok(())
                }
                EgressResolution::DeliveryUnknown => {
                    self.delivery_unknown = Some(0);
                    Err(AdapterRuntimeError::ReplyUndeliverable)
                }
            };
        }
        if let Some(request_id) = token
            .deny_request()
            .filter(|(_, replay)| !replay)
            .map(|(id, _)| id)
            .or_else(|| token.allow_request())
            .or_else(|| token.cancelled_permission_request())
            && let Some(result) = self.settle_elicitation(request_id, Some(resolution))
        {
            return result;
        }
        if let Some(request_id) = token.cancelled_permission_request() {
            return self.settle_deny_egress(request_id, false, resolution);
        }
        if let Some((request_id, replay)) = token.deny_request() {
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
        let id = token
            .request_id()
            .ok_or(AdapterRuntimeError::EgressIntent)?;
        if self.title_read_write(id, resolution) || self.native_read_write(id, resolution) {
            return Ok(());
        }
        if !self.pending.contains_key(&id) || self.delivery_unknown.is_some() {
            return Err(AdapterRuntimeError::EgressIntent);
        }
        if matches!(
            resolution,
            EgressResolution::QueueRejected | EgressResolution::WriteZeroBytes
        ) {
            let pending = self
                .pending
                .remove(&id)
                .ok_or(AdapterRuntimeError::EgressIntent)?;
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
            if let Some(turn) = self.active.as_mut().and_then(|active| active.turn.as_mut())
                && turn.request_id == id
            {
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
        let record = self
            .permissions
            .get_mut(request_id)
            .filter(|record| record.reply == PermissionReply::Deny)
            .ok_or(AdapterRuntimeError::MandatoryDenyTeardown)?;
        if replay {
            return (record.state == PermissionState::Written
                && resolution == EgressResolution::Written)
                .then_some(())
                .ok_or(AdapterRuntimeError::MandatoryDenyTeardown);
        }
        record.state = match (record.state, resolution) {
            (PermissionState::Committed, EgressResolution::Queued)
            | (PermissionState::Queued, EgressResolution::Queued) => PermissionState::Queued,
            (PermissionState::Queued, EgressResolution::Written)
            | (PermissionState::Committed, EgressResolution::Written) => PermissionState::Written,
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
            .filter(|record| {
                matches!(
                    record.reply,
                    PermissionReply::AllowOnce | PermissionReply::AllowAlways
                )
            })
            .ok_or(AdapterRuntimeError::EgressIntent)?;
        record.state = match (record.state, resolution) {
            (PermissionState::Pending, EgressResolution::Queued)
            | (PermissionState::Queued, EgressResolution::Queued) => PermissionState::Queued,
            (PermissionState::Queued, EgressResolution::Written)
            | (PermissionState::Pending, EgressResolution::Written) => PermissionState::Written,
            (PermissionState::Written, EgressResolution::Queued)
            | (PermissionState::Written, EgressResolution::Written) => PermissionState::Written,
            _ => return Err(AdapterRuntimeError::EgressIntent),
        };
        let translator_id =
            (resolution == EgressResolution::Written).then(|| record.translator_id.clone());
        if let Some(translator_id) = translator_id
            && let Some(active) = self.active.as_mut()
        {
            active.translator.permission_allow_settled(&translator_id);
        }
        Ok(())
    }

    fn rollback_prompt(&mut self, request_id: u64) -> Result<(), AdapterRuntimeError> {
        let active = self
            .active
            .as_mut()
            .ok_or(AdapterRuntimeError::EgressIntent)?;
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
