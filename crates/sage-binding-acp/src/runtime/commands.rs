use sage_acp_core::{
    adapter::{
        AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterRuntimeError,
        EgressResolution, EgressToken, HarnessAdapter, ResourceMapper as SharedResourceMapper,
    },
    transport::{Frame, request_payload_digest},
};
use sage_acp_protocol::{
    intent::CapabilitySnapshotV1,
    session_config::{ConfigIntent, SessionConfig},
};

use super::StandardAcpRuntime;
use sage_acp_core::wire::decode_frame;

impl HarnessAdapter for StandardAcpRuntime {
    fn child_read_pending(&self) -> bool {
        self.may_receive_title_response() || self.pending_native_read.is_some()
    }
    fn native_rpc_pending(&self) -> bool {
        self.pending_native_read.is_some()
    }
    fn native_read(
        &mut self,
        read: &sage_acp_core::goal::NativeRead,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.native_read_command(read)
    }
    fn take_native_rpc_reply(&mut self) -> Option<sage_acp_core::goal::NativeRpcReply> {
        self.native_rpc_reply.take()
    }
    fn abandon_passive_read(&mut self) {
        self.pending_native_read = None;
    }
    fn discard_invalid_response(
        &mut self,
        frame: &Frame,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let id = sage_acp_core::adapter::response_id_for_discard(frame)
            .ok_or(AdapterRuntimeError::Frame)?;
        self.accept_oversized_response(id)?;
        AdapterBatch::new(vec![AdapterEvent::Absorbed], Vec::new())
    }
    fn accept_oversized_response(&mut self, id: u64) -> Result<(), AdapterRuntimeError> {
        if self.reject_title_read(id) {
            return Ok(());
        }
        if self
            .pending_native_read
            .as_ref()
            .is_some_and(|pending| pending.request_id == id)
        {
            self.pending_native_read = None;
            self.native_rpc_reply = Some(sage_acp_core::goal::NativeRpcReply::TooLarge);
            return Ok(());
        }
        Err(AdapterRuntimeError::Frame)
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
        error: sage_acp_core::transport::StructuralError,
        resources: &dyn SharedResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if let Ok(batch) = self.discard_invalid_response(frame) {
            return Ok(batch);
        }
        match super::dense::try_compact_dense_notification(frame, error) {
            Some(super::dense::DenseAcpFrame::Compacted(value)) => {
                self.ingest_notification(value, resources, None)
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
        sage_acp_core::command_list::surface::update_commands(
            &value,
            active.external_id.as_str(),
            &mut active.commands,
        )
        .map(|_| ())
    }
    fn available_commands(&self) -> std::sync::Arc<sage_acp_core::command_list::CommandState> {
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
        action: &sage_acp_core::goal::GoalAction,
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
        self.flush_deferred_cancel()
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
    fn refusal_detail(&self) -> Option<sage_acp_core::adapter::RefusalDetail> {
        self.refusal_detail.clone()
    }

    fn cancel_permission(
        &mut self,
        request_id: &sage_acp_protocol::contract::SageServerRequestId,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if let Some(result) = self.cancel_elicitation(request_id.as_str()) {
            return result;
        }
        self.cancel_pending_permission(request_id)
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
        Ok(self.translate(events)?.into_parts().0)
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
            self.ingest_notification(value, resources, digest)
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
        Ok(None)
    }
}
