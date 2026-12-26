use sage_acp_core::{
    AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterRuntimeError,
    EgressResolution, EgressToken, Frame, HarnessAdapter, HarnessReplyKind, OrAdapterError,
    OversizedResponseOutcome, ResourceMapper as SharedResourceMapper, decode_frame,
    request_payload_digest,
};
use sage_acp_protocol::{
    intent::CapabilitySnapshotV1,
    session_config::{ConfigIntent, SessionConfig},
};
use serde_json::Value;

use super::{
    StandardAcpRuntime, answer,
    dense::{DenseAcpFrame, try_compact_dense_frame},
    ingress::with_closing,
    map_translation, permission_identity, sending,
    session_ops::SessionOpen,
    telling,
};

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
        let id = sage_acp_core::response_id_for_discard(frame).or_frame()?;
        match self.accept_oversized_response(&sage_acp_core::EnvelopeId::Num(id)) {
            OversizedResponseOutcome::Matched => telling(AdapterEvent::Absorbed),
            _ => Err(AdapterRuntimeError::Frame),
        }
    }
    fn accept_oversized_response(
        &mut self,
        id: &sage_acp_core::EnvelopeId,
    ) -> OversizedResponseOutcome {
        let Some(id) = id.as_u64() else {
            return OversizedResponseOutcome::Unknown;
        };
        if self.reject_title_read(id) {
            return OversizedResponseOutcome::Matched;
        }
        if self
            .pending_native_read
            .take_if(|pending| pending.request_id == id)
            .is_some()
        {
            self.native_rpc_reply = Some(sage_acp_core::NativeRpcReply::TooLarge);
            return OversizedResponseOutcome::Matched;
        }
        if self.pending.contains_key(&id) {
            return OversizedResponseOutcome::Violation;
        }
        OversizedResponseOutcome::Unknown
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
        match try_compact_dense_frame(frame, error).or_frame()? {
            DenseAcpFrame::Compacted(value) => {
                let wire_id = permission_identity(value.get("id"));
                let digest = request_digest(frame, &value)?;
                match (
                    self.ingest_notification(value, resources, digest, true),
                    wire_id,
                ) {
                    (Err(_), Ok((_, _, wire_id))) => refuse_dense_request(&wire_id),
                    (outcome, _) => outcome,
                }
            }
            DenseAcpFrame::RefuseRequest(id) => {
                refuse_dense_request(&permission_identity(Some(&id))?.2)
            }
            DenseAcpFrame::IgnoreUnprojected => telling(AdapterEvent::IgnoredLate),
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
        let value = serde_json::from_slice(frame.as_bytes()).or_frame()?;
        let active = self.active.as_mut().or_frame()?;
        sage_acp_core::update_commands(&value, active.external_id.as_str(), &mut active.commands)
            .map(|_| ())
    }
    fn available_commands(&self) -> std::sync::Arc<sage_acp_core::CommandState> {
        self.active
            .as_ref()
            .map(|active| active.commands.clone())
            .unwrap_or_default()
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
                .map_err(map_translation)?,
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
                self.open_session(SessionOpen::New {
                    root: native_root,
                    model,
                })
            }
            AdapterCommand::ResumeSession {
                external_session_id,
                native_root,
                model,
            } => self.open_session(SessionOpen::Resume {
                external_session_id,
                root: native_root,
                model,
            }),
            AdapterCommand::LoadSession {
                external_session_id,
            } => self.open_session(SessionOpen::Load {
                external_session_id,
            }),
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
        let Some(active) = self.active.as_mut().filter(|active| active.turn.is_some()) else {
            return Ok(Vec::new());
        };
        let drained = active.coalescer.drain();
        let events = with_closing(drained, active.translator.unfinished_replies());
        self.translate_events(events)
    }

    fn ingest(
        &mut self,
        frame: &Frame,
        resources: &dyn SharedResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let value = decode_frame(frame.as_bytes()).or_frame()?;
        self.ingest_decoded(frame, value, resources)
    }

    fn ingest_decoded(
        &mut self,
        frame: &Frame,
        value: Value,
        resources: &dyn SharedResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if self.read_title_response(&value, frame.len()) {
            return telling(AdapterEvent::Absorbed);
        }
        if self.try_ingest_native_read_response(&value, frame.len()) {
            return telling(AdapterEvent::IgnoredLate);
        }
        if value.get("method").is_some() {
            let digest = request_digest(frame, &value)?;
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

fn request_digest(frame: &Frame, value: &Value) -> Result<Option<[u8; 32]>, AdapterRuntimeError> {
    value
        .get("id")
        .map(|_| request_payload_digest(frame).or_frame())
        .transpose()
}

fn refuse_dense_request(wire_id: &Value) -> Result<AdapterBatch, AdapterRuntimeError> {
    sending(answer(
        wire_id,
        Err((-32000, "Dense request refused")),
        EgressToken::harness_reply(HarnessReplyKind::Rejected),
    )?)
}
