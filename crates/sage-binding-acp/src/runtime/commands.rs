use sage_acp_core::{
    AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterRuntimeError,
    EgressResolution, EgressToken, Frame, HarnessAdapter, ResourceMapper as SharedResourceMapper,
    request_payload_digest,
};
use sage_acp_protocol::{
    intent::CapabilitySnapshotV1,
    session_config::{ConfigIntent, SessionConfig},
};

use super::StandardAcpRuntime;
use sage_acp_core::decode_frame;

impl HarnessAdapter for StandardAcpRuntime {
    fn child_read_pending(&self) -> bool {
        self.may_receive_title_response() || self.pending_native_read.is_some()
    }
    fn native_rpc_pending(&self) -> bool {
        self.pending_native_read.is_some()
    }
    fn native_read(
        &mut self,
        read: &sage_acp_core::NativeRead,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.native_read_command(read)
    }
    fn take_native_rpc_reply(&mut self) -> Option<sage_acp_core::NativeRpcReply> {
        self.native_rpc_reply.take()
    }
    fn abandon_passive_read(&mut self) {
        self.pending_native_read = None;
    }
    fn discard_invalid_response(
        &mut self,
        frame: &Frame,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let id = sage_acp_core::response_id_for_discard(frame).ok_or(AdapterRuntimeError::Frame)?;
        match self.accept_oversized_response(&sage_acp_core::EnvelopeId::Num(id)) {
            sage_acp_core::OversizedResponseOutcome::Matched => {
                AdapterBatch::new(vec![AdapterEvent::Absorbed], Vec::new())
            }
            sage_acp_core::OversizedResponseOutcome::Unknown
            | sage_acp_core::OversizedResponseOutcome::Violation => Err(AdapterRuntimeError::Frame),
        }
    }
    fn accept_oversized_response(
        &mut self,
        id: &sage_acp_core::EnvelopeId,
    ) -> sage_acp_core::OversizedResponseOutcome {
        let Some(id) = id.as_u64() else {
            return sage_acp_core::OversizedResponseOutcome::Unknown;
        };
        if self.reject_title_read(id) {
            return sage_acp_core::OversizedResponseOutcome::Matched;
        }
        if self
            .pending_native_read
            .as_ref()
            .is_some_and(|pending| pending.request_id == id)
        {
            self.pending_native_read = None;
            self.native_rpc_reply = Some(sage_acp_core::NativeRpcReply::TooLarge);
            return sage_acp_core::OversizedResponseOutcome::Matched;
        }
        if self.pending.contains_key(&id) {
            return sage_acp_core::OversizedResponseOutcome::Violation;
        }
        sage_acp_core::OversizedResponseOutcome::Unknown
    }
    fn oversize_notification(
        &mut self,
        method: Option<sage_acp_core::BoundedMethodTag>,
        bytes: u64,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        tracing::warn!(
            method = method.as_ref().map_or("unknown", |m| m.as_str()),
            bytes,
            "Standard ACP skipped an oversized notification exceeding frame byte limit"
        );
        Ok(None)
    }
    fn recover_structural_frame(
        &mut self,
        frame: &Frame,
        error: sage_acp_core::StructuralError,
        resources: &dyn SharedResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if let Ok(batch) = self.discard_invalid_response(frame) {
            return Ok(batch);
        }
        match super::dense::try_compact_dense_frame(frame, error) {
            Some(super::dense::DenseAcpFrame::Compacted(value)) => {
                let wire_id = value
                    .get("id")
                    .and_then(|id| super::permission_identity(Some(id)).ok())
                    .map(|(_, _, wire)| wire);
                let digest = value
                    .get("id")
                    .is_some()
                    .then(|| request_payload_digest(frame).map_err(|_| AdapterRuntimeError::Frame))
                    .transpose()?;
                match self.ingest_notification(value, resources, digest, true) {
                    Ok(batch) => Ok(batch),
                    Err(_) if wire_id.is_some() => {
                        dense_request_refusal_batch(wire_id.expect("checked"))
                    }
                    Err(err) => Err(err),
                }
            }
            Some(super::dense::DenseAcpFrame::RefuseRequest(wire_val)) => {
                let (_, _, wire) = super::permission_identity(Some(&wire_val))?;
                dense_request_refusal_batch(wire)
            }
            Some(super::dense::DenseAcpFrame::IgnoreUnprojected) => {
                AdapterBatch::new(vec![AdapterEvent::IgnoredLate], Vec::new())
            }
            None => Err(AdapterRuntimeError::Frame),
        }
    }
    fn title_requires_teardown(&self) -> bool {
        self.delivery_unknown.is_some()
    }
    fn start_title(&mut self, _input: &str) -> Result<(), AdapterRuntimeError> {
        // Profiles that do not accept harness session titles stay on Sage's
        // heuristic prompt title; no out-of-band title process is spawned.
        if !self.profile.accept_session_info_title {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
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
        sage_acp_core::update_commands(&value, active.external_id.as_str(), &mut active.commands)
            .map(|_| ())
    }
    fn available_commands(&self) -> std::sync::Arc<sage_acp_core::CommandState> {
        self.active
            .as_ref()
            .map_or_else(std::sync::Arc::default, |a| {
                std::sync::Arc::clone(&a.commands)
            })
    }
    fn capabilities(&self) -> Option<CapabilitySnapshotV1> {
        let mut caps = self.capabilities.clone()?;
        let ceiling = self.profile.capability_ceiling;
        if let Some(active) = self.active.as_ref() {
            caps.native_session_compact =
                ceiling.native_session_compact && active.commands.has("compact");
            caps.goal.set = ceiling.goal_set && active.commands.has("goal");
        }
        Some(caps)
    }
    fn catalog_capabilities(&self) -> Option<CapabilitySnapshotV1> {
        self.capabilities()
    }
    fn prepare_goal_command(
        &mut self,
        action: &sage_acp_core::GoalAction,
    ) -> Result<bool, AdapterRuntimeError> {
        self.prepare_goal(action)
    }
    fn defer_cancel(&mut self) -> bool {
        self.defer_cancel_turn()
    }
    fn answers_delivered(
        &mut self,
        _resources: &dyn SharedResourceMapper,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        let started = match self.active.as_mut() {
            Some(active) => active
                .translator
                .start_allowed_tools()
                .map_err(super::map_translation)?,
            None => Vec::new(),
        };
        let cancel = self.flush_deferred_cancel()?;
        if started.is_empty() {
            return Ok(cancel);
        }
        let egress = cancel.map_or_else(Vec::new, |batch| batch.into_parts().1);
        AdapterBatch::new(self.translate_events(started)?, egress).map(Some)
    }
    fn next_request_deadline(&self) -> Option<std::time::Instant> {
        if self.safety_alerted {
            return None;
        }
        self.active
            .as_ref()
            .and_then(|active| active.coalescer.deadline())
    }
    fn poll_request_deadlines(
        &mut self,
        _resources: &dyn SharedResourceMapper,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        if self.safety_alerted {
            return Ok(None);
        }
        let Some(flushed) = self
            .active
            .as_mut()
            .and_then(|active| active.coalescer.poll(std::time::Instant::now()))
        else {
            return Ok(None);
        };
        let mut all = std::mem::take(&mut self.deferred);
        all.extend(flushed);
        self.translate(all).map(Some)
    }
    fn session_config(&self) -> Option<SessionConfig> {
        self.session_config.clone()
    }
    fn config_pending(&self) -> bool {
        self.config_pending
    }
    fn config_hydrating(&self) -> bool {
        self.config_hydrating
    }
    fn configure(
        &mut self,
        intent: &ConfigIntent,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.configure_session(intent)
    }
    fn usage(&self) -> Option<std::sync::Arc<sage_acp_protocol::usage::UsageCell>> {
        self.usage_cell.clone()
    }
    fn refusal_detail(&self) -> Option<sage_acp_core::RefusalDetail> {
        self.refusal_detail.clone()
    }

    fn cancel_permission(
        &mut self,
        request_id: &sage_acp_protocol::contract::SageServerRequestId,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        if let Some(result) = self.cancel_elicitation(request_id.as_str()) {
            return result.map(Some);
        }
        self.cancel_pending_permission(request_id).map(Some)
    }

    fn command(&mut self, command: AdapterCommand) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.delivery_unknown.is_some() {
            return Err(AdapterRuntimeError::Operation);
        }
        match command {
            AdapterCommand::Steer {
                prompt,
                client_message_id,
            } => self.steer(prompt, client_message_id),
            AdapterCommand::Initialize => self.initialize(),
            AdapterCommand::NewSession { native_root, model } => {
                self.new_session_cmd(native_root, model)
            }
            AdapterCommand::ResumeSession {
                external_session_id,
                native_root,
                model,
            } => self.resume_session_cmd(external_session_id, native_root, model),
            AdapterCommand::LoadSession {
                external_session_id,
            } => self.load_session_cmd(external_session_id),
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
            } => self.resolve_permission_command(request_id, decision),
            AdapterCommand::ModelPage { .. } => Err(AdapterRuntimeError::UnsupportedCommand),
        }
    }

    fn unfinished_replies(&mut self) -> Result<Vec<AdapterEvent>, AdapterRuntimeError> {
        let events = match self.active.as_mut() {
            Some(active) if active.turn.is_some() => {
                let mut drained = active.coalescer.drain();
                let mut unfinished = active.translator.unfinished_replies();
                drained.retain(|event| {
                    let super::super::translator::AdapterEvent::Item { external_key, .. } = event
                    else {
                        return true;
                    };
                    !unfinished.iter().any(|item| {
                        matches!(
                            item,
                            super::super::translator::AdapterEvent::Item {
                                external_key: unfinished_key,
                                ..
                            } if unfinished_key == external_key
                        )
                    })
                });
                drained.append(&mut unfinished);
                drained
            }
            _ => return Ok(Vec::new()),
        };
        self.translate_events(events)
    }

    fn ingest(
        &mut self,
        frame: &Frame,
        resources: &dyn SharedResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let value = decode_frame(frame.as_bytes()).map_err(|_| AdapterRuntimeError::Frame)?;
        self.ingest_decoded(frame, value, resources)
    }

    fn ingest_decoded(
        &mut self,
        frame: &Frame,
        value: serde_json::Value,
        resources: &dyn SharedResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if self.read_title_response(&value, frame.len()) {
            return AdapterBatch::new(vec![AdapterEvent::Absorbed], Vec::new());
        }
        if self.try_ingest_native_read_response(&value, frame.len()) {
            return AdapterBatch::new(vec![AdapterEvent::IgnoredLate], Vec::new());
        }
        if value.get("method").is_some() {
            let digest = value
                .get("id")
                .is_some()
                .then(|| request_payload_digest(frame).map_err(|_| AdapterRuntimeError::Frame))
                .transpose()?;
            self.ingest_notification(value, resources, digest, false)
        } else {
            self.ingest_response(value)
        }
    }

    fn commit_mandatory_egress(&mut self, token: &EgressToken) -> Result<(), AdapterRuntimeError> {
        self.commit_mandatory_egress_inner(token)
    }

    fn resolve_egress(
        &mut self,
        token: EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        self.resolve_egress_inner(token, resolution)
    }

    fn held_batch(&mut self) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        self.held.next_batch()
    }
}

fn dense_request_refusal_batch(
    wire: serde_json::Value,
) -> Result<AdapterBatch, AdapterRuntimeError> {
    let reply = serde_json::json!({
        "jsonrpc": "2.0",
        "id": wire,
        "error": {
            "code": -32000,
            "message": "Dense request refused"
        }
    });
    AdapterBatch::new(
        Vec::new(),
        vec![AdapterEgress::new(
            super::outbound(reply)?,
            EgressToken::harness_reply(sage_acp_core::HarnessReplyKind::Rejected),
        )],
    )
}
