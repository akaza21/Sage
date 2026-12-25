use sage_acp_core::{
    AdapterEgress, AdapterRuntimeError, EgressResolution, EgressToken, OutboundFrame, Prompt,
    resolve_later_permission,
};
use sage_acp_protocol::{
    contract::{RequiredText, SageServerRequestId},
    intent::ExternalId,
    lifecycle::ServerRequestState,
    permissions::PermissionDecision,
};

use super::super::CodexRuntime;
use crate::state::ASYNC_USER_INPUT_TOOL;

impl CodexRuntime {
    pub(super) fn resolve_later_permission(
        &mut self,
        request_id: &SageServerRequestId,
        decision: &PermissionDecision,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let pending = self
            .inner
            .resolve_pending_permission(request_id.as_str(), decision)
            .map_err(|_| AdapterRuntimeError::LaterPermissionMiss)?;
        match pending {
            Some((_, bytes, method)) if *decision != PermissionDecision::Ask => {
                let reply = if method == ASYNC_USER_INPUT_TOOL {
                    self.steer_with_answer(request_id, bytes)?
                } else {
                    let frame =
                        OutboundFrame::new(bytes).map_err(|_| AdapterRuntimeError::Frame)?;
                    AdapterEgress::new(frame, EgressToken::protocol_notification())
                };
                resolve_later_permission(request_id, decision, Some(reply))
                    .map_err(|_| AdapterRuntimeError::LaterPermissionMiss)?
                    .ok_or(AdapterRuntimeError::LaterPermissionMiss)
            }
            _ => Err(AdapterRuntimeError::Operation),
        }
    }

    fn steer_with_answer(
        &mut self,
        request_id: &SageServerRequestId,
        message: Vec<u8>,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let message = String::from_utf8(message).map_err(|_| AdapterRuntimeError::Frame)?;
        let prompt =
            Prompt::new("questionAnswer", message).map_err(|_| AdapterRuntimeError::Frame)?;
        let message_id = RequiredText::new("clientMessageId", request_id.as_str())
            .map_err(|_| AdapterRuntimeError::Frame)?;
        self.request(|adapter, id| adapter.steer(id, &prompt, &message_id))
    }

    pub(super) fn cancel_pending_permission(
        &mut self,
        request_id: &SageServerRequestId,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        let reply = (self.inner)
            .cancelled_permission_response(request_id.as_str())
            .map_err(|_| AdapterRuntimeError::PermissionIntent)?;
        let Some(bytes) = reply else {
            return (self.inner)
                .advance_permission(request_id.as_str(), ServerRequestState::Cancelled)
                .map(|()| None)
                .map_err(|_| AdapterRuntimeError::PermissionIntent);
        };
        let frame = OutboundFrame::new(bytes).map_err(|_| AdapterRuntimeError::Frame)?;
        let external = ExternalId::new("permissionRequest", request_id.as_str())
            .map_err(|_| AdapterRuntimeError::PermissionIntent)?;
        Ok(Some(AdapterEgress::new(
            frame,
            EgressToken::permission_cancel(external),
        )))
    }

    pub(super) fn resolve_permission_egress(
        &mut self,
        token: &EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        if let Some(request_id) = token.allow_request() {
            let next = match resolution {
                EgressResolution::Queued => ServerRequestState::ResponseQueued,
                EgressResolution::Written => ServerRequestState::ResolvedAllowed,
                EgressResolution::QueueRejected
                | EgressResolution::WriteZeroBytes
                | EgressResolution::DeliveryUnknown => {
                    return Err(AdapterRuntimeError::MandatoryDenyTeardown);
                }
            };
            return self
                .inner
                .advance_permission(request_id, next)
                .map_err(|_| AdapterRuntimeError::MandatoryDenyTeardown);
        }
        if let Some(request_id) = token.cancelled_permission_request() {
            if matches!(
                resolution,
                EgressResolution::QueueRejected
                    | EgressResolution::WriteZeroBytes
                    | EgressResolution::DeliveryUnknown
            ) {
                return Err(AdapterRuntimeError::MandatoryDenyTeardown);
            }
            return self
                .inner
                .advance_permission(request_id, ServerRequestState::Cancelled)
                .map_err(|_| AdapterRuntimeError::MandatoryDenyTeardown);
        }
        let Some((request_id, replay)) = token.deny_request() else {
            return Err(AdapterRuntimeError::EgressIntent);
        };
        if matches!(
            resolution,
            EgressResolution::QueueRejected
                | EgressResolution::WriteZeroBytes
                | EgressResolution::DeliveryUnknown
        ) {
            return Err(AdapterRuntimeError::MandatoryDenyTeardown);
        }
        if replay {
            return Ok(());
        }
        let next = match resolution {
            EgressResolution::Queued => ServerRequestState::ResponseQueued,
            EgressResolution::Written => ServerRequestState::ResolvedDeclined,
            EgressResolution::QueueRejected
            | EgressResolution::WriteZeroBytes
            | EgressResolution::DeliveryUnknown => unreachable!(),
        };
        self.inner
            .advance_permission(request_id, next)
            .map_err(|_| AdapterRuntimeError::MandatoryDenyTeardown)
    }
}
