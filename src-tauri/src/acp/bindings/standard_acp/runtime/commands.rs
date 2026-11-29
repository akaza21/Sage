use crate::acp::{
    bindings::adapter::{
        AdapterBatch, AdapterCommand, AdapterEgress, AdapterRuntimeError, EgressResolution,
        EgressToken, HarnessAdapter, ResourceMapper as SharedResourceMapper,
    },
    transport::{Frame, request_payload_digest},
};
use sage_acp_protocol::intent::CapabilitySnapshotV1;
use sha2::{Digest, Sha256};

use super::super::wire::decode_frame;
use super::{
    PendingRequest, PermissionReply, PermissionState, StandardAcpRuntime,
    ingress::permission_egress, map_translation,
};

pub(super) fn response_id(value: &serde_json::Value) -> Result<u64, AdapterRuntimeError> {
    value
        .get("id")
        .and_then(serde_json::Value::as_u64)
        .filter(|id| *id <= i64::MAX as u64)
        .ok_or(AdapterRuntimeError::Frame)
}

pub(crate) fn scoped_permission_id(
    session: &sage_acp_protocol::contract::SageAgentSessionId,
    epoch: sage_acp_protocol::contract::RuntimeEpoch,
    wire: &str,
) -> Result<sage_acp_protocol::intent::ExternalId, AdapterRuntimeError> {
    let session_digest = Sha256::digest(session.as_str().as_bytes());
    let wire_digest = Sha256::digest(wire.as_bytes());
    sage_acp_protocol::intent::ExternalId::new(
        "permissionIntentId",
        format!(
            "standard-acp:{session_digest:x}:{}:{wire_digest:x}",
            epoch.get()
        ),
    )
    .map_err(|_| AdapterRuntimeError::Frame)
}

impl HarnessAdapter for StandardAcpRuntime {
    fn child_read_pending(&self) -> bool {
        self.may_receive_title_response()
    }
    fn discard_invalid_response(
        &mut self,
        frame: &Frame,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let id = crate::acp::bindings::adapter::response_id_for_discard(frame)
            .ok_or(AdapterRuntimeError::Frame)?;
        self.accept_oversized_response(id)?;
        AdapterBatch::new(
            vec![crate::acp::bindings::adapter::AdapterEvent::Absorbed],
            Vec::new(),
        )
    }
    fn accept_oversized_response(&mut self, id: u64) -> Result<(), AdapterRuntimeError> {
        self.reject_title_read(id)
            .then_some(())
            .ok_or(AdapterRuntimeError::Frame)
    }
    fn skips_oversize_frames(&self) -> bool {
        self.active.is_some()
    }
    fn oversize_frame_skipped(&mut self) {
        tracing::warn!(
            "Standard ACP skipped an oversized idless notification exceeding frame byte limit"
        );
    }
    fn recover_structural_frame(
        &mut self,
        frame: &Frame,
        error: crate::acp::transport::StructuralError,
        resources: &dyn SharedResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if let Ok(batch) = self.discard_invalid_response(frame) {
            return Ok(batch);
        }
        match super::dense::try_compact_dense_notification(frame, error) {
            Some(super::dense::DenseAcpFrame::Compacted(value)) => {
                self.ingest_notification(value, resources, None)
            }
            Some(super::dense::DenseAcpFrame::IgnoreUnprojected) => AdapterBatch::new(
                vec![crate::acp::bindings::adapter::AdapterEvent::IgnoredLate],
                Vec::new(),
            ),
            None => Err(AdapterRuntimeError::Frame),
        }
    }
    fn title_requires_teardown(&self) -> bool {
        self.delivery_unknown.is_some()
    }
    fn start_title(&mut self, _input: &str) -> Result<(), AdapterRuntimeError> {
        self.begin_title_read()
    }
    fn poll_title(&mut self) -> Option<AdapterEgress> {
        self.poll_title_read()
    }
    fn cancel_title(&mut self) {
        if let Some(read) = &mut self.title_read {
            read.finished = true;
        }
    }
    fn title_pending(&self) -> bool {
        self.title_read.as_ref().is_some_and(|r| !r.finished)
    }
    fn take_title_result(&mut self) -> Option<Option<String>> {
        self.title_read.as_mut()?.result.take()
    }

    fn receive_command_update(&mut self, frame: &Frame) -> Result<(), AdapterRuntimeError> {
        let value =
            serde_json::from_slice(frame.as_bytes()).map_err(|_| AdapterRuntimeError::Frame)?;
        let active = self.active.as_mut().ok_or(AdapterRuntimeError::Frame)?;
        super::super::surface::update_commands(
            &value,
            active.external_id.as_str(),
            &mut active.commands,
        )
        .map(|_| ())
    }
    fn available_commands(&self) -> std::sync::Arc<crate::acp::slash_commands::CommandState> {
        self.active
            .as_ref()
            .map_or_else(std::sync::Arc::default, |a| {
                std::sync::Arc::clone(&a.commands)
            })
    }
    fn capabilities(&self) -> Option<CapabilitySnapshotV1> {
        self.capabilities.clone()
    }

    fn refusal_detail(&self) -> Option<crate::acp::bindings::adapter::RefusalDetail> {
        self.refusal_detail.clone()
    }

    fn cancel_permission(
        &mut self,
        request_id: &sage_acp_protocol::contract::SageServerRequestId,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.cancel_elicitation(request_id.as_str())
            .unwrap_or(Err(AdapterRuntimeError::UnsupportedCommand))
    }

    fn command(&mut self, command: AdapterCommand) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.delivery_unknown.is_some() {
            return Err(AdapterRuntimeError::Operation);
        }
        match command {
            AdapterCommand::Steer { .. } => Err(AdapterRuntimeError::UnsupportedCommand),
            AdapterCommand::Initialize => self.initialize(),
            AdapterCommand::NewSession {
                native_root,
                model: None,
            } => self.new_session(native_root),
            AdapterCommand::Prompt {
                prompt,
                client_message_id,
                access_mode,
            } => self.prompt_with_mode(prompt, client_message_id, access_mode),
            AdapterCommand::Cancel => self.cancel(),
            AdapterCommand::CloseSession => self.close_session(),
            AdapterCommand::ResolvePermission {
                request_id,
                decision,
            } => {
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
                    sage_acp_protocol::permissions::PermissionDecision::AllowOnce => {
                        if record.allow_once_option_id.is_none() {
                            return Err(AdapterRuntimeError::UnsupportedCommand);
                        }
                        PermissionReply::AllowOnce
                    }
                    sage_acp_protocol::permissions::PermissionDecision::AllowAlways(_) => {
                        if record.allow_always_option_id.is_none() {
                            return Err(AdapterRuntimeError::UnsupportedCommand);
                        }
                        PermissionReply::AllowAlways
                    }
                    sage_acp_protocol::permissions::PermissionDecision::Deny(_) => {
                        PermissionReply::Deny
                    }
                    sage_acp_protocol::permissions::PermissionDecision::Ask => {
                        return Err(AdapterRuntimeError::Operation);
                    }
                    sage_acp_protocol::permissions::PermissionDecision::Answer(_) => {
                        return Err(AdapterRuntimeError::UnsupportedCommand);
                    }
                };
                let external = sage_acp_protocol::intent::ExternalId::new(
                    "permissionRequest",
                    request_id.as_str(),
                )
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
            AdapterCommand::ModelPage { .. }
            | AdapterCommand::ResumeSession { .. }
            | AdapterCommand::LoadSession { .. }
            | AdapterCommand::NewSession { model: Some(_), .. } => {
                Err(AdapterRuntimeError::UnsupportedCommand)
            }
        }
    }

    fn unfinished_replies(
        &mut self,
    ) -> Result<Vec<crate::acp::bindings::adapter::AdapterEvent>, AdapterRuntimeError> {
        let events = match self.active.as_mut() {
            Some(active) if active.turn.is_some() => active.translator.unfinished_replies(),
            _ => return Ok(Vec::new()),
        };
        Ok(self.translate(events)?.into_parts().0)
    }

    fn ingest(
        &mut self,
        frame: &Frame,
        resources: &dyn SharedResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let value = decode_frame(frame.as_bytes()).map_err(|_| AdapterRuntimeError::Frame)?;
        if self.read_title_response(&value, frame.len()) {
            return AdapterBatch::new(
                vec![crate::acp::bindings::adapter::AdapterEvent::Absorbed],
                Vec::new(),
            );
        }
        if value.get("method").is_some() {
            let digest = value
                .get("id")
                .is_some()
                .then(|| request_payload_digest(frame).map_err(|_| AdapterRuntimeError::Frame))
                .transpose()?;
            self.ingest_notification(value, resources, digest)
        } else {
            self.ingest_response(value)
        }
    }

    fn commit_mandatory_egress(&mut self, token: &EgressToken) -> Result<(), AdapterRuntimeError> {
        if let Some(request_id) = token.cancelled_permission_request() {
            return self
                .settle_elicitation(request_id, None)
                .unwrap_or(Err(AdapterRuntimeError::MandatoryDenyTeardown));
        }
        let (request_id, replay) = token
            .deny_request()
            .ok_or(AdapterRuntimeError::EgressIntent)?;
        if !replay && let Some(result) = self.settle_elicitation(request_id, None) {
            return result;
        }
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

    fn resolve_egress(
        &mut self,
        token: EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        if token.is_client_fs_response() {
            return matches!(
                resolution,
                EgressResolution::Queued | EgressResolution::Written
            )
            .then_some(())
            .ok_or(AdapterRuntimeError::MandatoryDenyTeardown);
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
        if let Some((request_id, replay)) = token.deny_request() {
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
                | (PermissionState::Committed, EgressResolution::Written) => {
                    PermissionState::Written
                }
                _ => return Err(AdapterRuntimeError::MandatoryDenyTeardown),
            };
            return Ok(());
        }
        if let Some(request_id) = token.allow_request() {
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
            return Ok(());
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
        if self.title_read_write(id, resolution) {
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
                PendingRequest::CloseSession => self.close_pending = false,
                _ => {}
            }
        } else if resolution == EgressResolution::DeliveryUnknown {
            self.delivery_unknown = Some(id);
        }
        Ok(())
    }
    fn held_batch(&mut self) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        Ok(None)
    }
}

impl StandardAcpRuntime {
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
