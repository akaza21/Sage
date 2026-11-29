use super::*;
use crate::acp::{
    bindings::adapter::{
        AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterOptionalEgress,
        AdapterRuntimeError, EgressResolution, EgressToken, HarnessAdapter, HarnessTurnAuthority,
        ResourceMapper,
    },
    transport::{Frame, OutboundFrame},
};
use sage_acp_protocol::{
    contract::RequiredText, intent::ExternalId, lifecycle::ServerRequestState,
};

use super::super::{request::RequestKind, state::CodexAdapter};

impl HarnessAdapter for CodexRuntime {
    fn command_catalog_path(&self, frame: &Frame) -> crate::acp::transport::CommandWirePath {
        self.inner.command_catalog_path(frame.as_bytes())
    }

    fn start_title(&mut self, input: &str) -> Result<(), AdapterRuntimeError> {
        self.begin_title(input)
    }
    fn poll_title(&mut self) -> Option<AdapterEgress> {
        self.next_title_frame()
    }
    fn cancel_title(&mut self) {
        if let Some(request) = &mut self.title {
            if !request.cancelled && request.result.is_none() {
                request.preempted = true;
            }
            request.cancel();
        }
    }
    fn title_pending(&self) -> bool {
        self.title.as_ref().is_some_and(|t| !t.finished)
    }
    fn title_requires_teardown(&self) -> bool {
        self.poisoned
            || self.title.as_ref().is_some_and(|t| {
                !t.finished
                    && t.cleanup_deadline
                        .is_some_and(|d| std::time::Instant::now() >= d)
            })
    }
    fn take_title_result(&mut self) -> Option<Option<String>> {
        self.title.as_mut()?.result.take()
    }

    fn frames_repeat_terminal(&self, frames: &[Frame], resources: &dyn ResourceMapper) -> bool {
        self.ingests_as_duplicate_terminals(frames, resources)
    }
    fn frame_rejection_note(&self) -> Option<&'static str> {
        self.last_rejection_note
    }
    fn discard_invalid_response(
        &mut self,
        frame: &Frame,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.discard_invalid_answer(frame)
    }
    fn recover_structural_frame(
        &mut self,
        frame: &Frame,
        error: crate::acp::transport::StructuralError,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.recover_dense_frame(frame, error, resources)
    }
    fn available_commands(&self) -> std::sync::Arc<crate::acp::slash_commands::CommandState> {
        self.inner.project_terminal_handoff();
        self.inner.skills()
    }
    fn prompt_refusal(
        &self,
        prompt: &crate::acp::transcript_quote::Prompt,
        access: sage_acp_protocol::access_mode::SessionAccessMode,
    ) -> Option<&'static str> {
        self.inner.prompt_refusal(prompt, access)
    }
    fn discover_commands(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        let wanted = self.inner.skills_wanted();
        wanted
            .then(|| self.request(CodexAdapter::skills_list))
            .transpose()
    }
    fn refresh_commands(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        if self.inner.skills_read_pending() {
            return Ok(None);
        }
        self.inner.skills_changed();
        self.discover_commands()
    }
    fn model_config_hydration(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        Ok(self.request_model_config())
    }
    fn finish_model_config_hydration(&mut self) {
        self.model_catalog_idle_only = true;
    }
    fn session_config(&self) -> Option<sage_acp_protocol::session_config::SessionConfig> {
        self.session_config.clone()
    }
    fn config_hydrating(&self) -> bool {
        self.catalogue_pending()
    }

    fn configure(
        &mut self,
        intent: &sage_acp_protocol::session_config::ConfigIntent,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.configure_thread(intent).map(|()| None)
    }
    fn provisional_turn_pending(&self) -> bool {
        self.inner.has_provisional_turn() || self.inner.has_action_handoff()
    }
    fn defer_cancel(&mut self) -> bool {
        self.inner.defer_cancel()
    }
    fn goal_get(&mut self) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        if self.inner.goal_supported() {
            match self.request(CodexAdapter::goal_get) {
                Ok(egress) => Ok(Some(egress)),
                Err(error) => {
                    self.inner.goal_unavailable();
                    Err(error)
                }
            }
        } else {
            Ok(None)
        }
    }

    fn goal_state(&self) -> Option<&crate::acp::goal::GoalState> {
        Some(self.inner.goal_state())
    }

    fn goal_pending(&self) -> bool {
        self.inner.goal_mutation_pending()
    }

    fn native_rpc_pending(&self) -> bool {
        self.inner.goal_mutation_pending()
            || self.inner.child_read_pending()
            || self.inner.fork_rpc_pending()
            || self.inner.rate_limits_read_pending()
            || self.inner.terminals_pending()
            || self.inner.revert_pending()
            || self.inner.mcp_pending()
    }

    fn usage(&self) -> Option<std::sync::Arc<sage_acp_protocol::usage::UsageCell>> {
        Some(std::sync::Arc::clone(&self.usage))
    }

    fn read_usage(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.native_rpc_reply = None;
        self.request(CodexAdapter::rate_limits_read)
    }

    fn abandon_passive_read(&mut self) {
        self.inner.abandon_rate_limits_read();
        self.inner.abandon_mcp_read();
        self.inner.abandon_terminals_list();
        self.inner.abandon_native_read();
    }

    fn background_terminals(
        &mut self,
        action: &crate::acp::background_terminals::TerminalAction,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.native_rpc_reply = None;
        self.request(|adapter, id| adapter.background_terminals(id, action))
    }

    /// Each read whose reply may be past the frame bound keeps the decoder
    /// in recoverable mode.
    fn child_read_pending(&self) -> bool {
        self.inner.oversize_recoverable() || self.may_receive_title_response()
    }
    fn skips_oversize_frames(&self) -> bool {
        self.inner.has_bound_thread()
    }
    fn oversize_frame_skipped(&mut self) {
        tracing::warn!(
            "Codex skipped an oversized idless protocol notification exceeding frame byte limit"
        );
    }

    fn answered_control(
        &mut self,
        control: &sage_acp_protocol::session_control::SessionControl,
    ) -> bool {
        self.answered_undo(control)
    }
    fn session_control(
        &mut self,
        control: &sage_acp_protocol::session_control::SessionControl,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.control_request(control)
    }

    fn fork_session(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.fork_request(None)
    }

    fn release_fork(&mut self, fork: &ExternalId, done: bool) -> AdapterOptionalEgress {
        self.release_fork_request(fork, done)
    }
    fn defer_fork_release(&mut self, fork: &ExternalId, done: bool) -> bool {
        self.defer_fork_release_request(fork, done)
    }
    fn deferred_fork_release(&mut self) -> AdapterOptionalEgress {
        self.deferred_fork_release_request()
    }

    fn native_read(
        &mut self,
        read: &crate::acp::goal::NativeRead,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.native_rpc_reply = None;
        self.request(|adapter, id| adapter.native_read(id, read))
    }

    fn accept_oversized_response(&mut self, id: u64) -> Result<(), AdapterRuntimeError> {
        if self.reject_title_response(id) {
            return Ok(());
        }
        if self.inner.skills_oversized(id) {
            return Ok(());
        }
        let native = if self.inner.fork_pending() == Some(id) {
            // The native fork happened, but its new thread id is beyond the
            // frame bound; Sage creates no Chat for it.
            self.inner.complete_fork(id).map(|_| true)
        } else {
            self.inner.oversized_child_response(id)
        };
        if native.map_err(map_adapter)? {
            self.native_rpc_reply = Some(crate::acp::goal::NativeRpcReply::TooLarge);
        }
        Ok(())
    }

    fn take_native_rpc_reply(&mut self) -> Option<crate::acp::goal::NativeRpcReply> {
        self.native_rpc_reply.take()
    }

    fn mutate_goal(
        &mut self,
        action: crate::acp::goal::GoalAction,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.native_rpc_reply = None;
        match action {
            crate::acp::goal::GoalAction::Set { .. } => {
                Err(AdapterRuntimeError::UnsupportedCommand)
            }
            crate::acp::goal::GoalAction::PauseExisting => self.request(CodexAdapter::goal_pause),
            crate::acp::goal::GoalAction::ClearExisting => self.request(CodexAdapter::goal_clear),
        }
    }

    fn capabilities(&self) -> Option<sage_acp_protocol::intent::CapabilitySnapshotV1> {
        self.inner.effective_capabilities().ok()
    }

    fn command(&mut self, command: AdapterCommand) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.poisoned {
            return Err(AdapterRuntimeError::Operation);
        }
        let method = command_method(&command);
        let result = match command {
            AdapterCommand::Initialize => self.request(CodexAdapter::initialize),
            AdapterCommand::ModelPage { cursor } => {
                if self.model_catalog_idle_only
                    || self.model_pages_seen >= sage_core::limits::LIMITS.codex.model_catalog_pages
                {
                    return Err(AdapterRuntimeError::Operation);
                }
                let egress = self.request(|adapter, id| adapter.models(id, cursor.as_ref()))?;
                self.model_list_requested = true;
                self.next_model_cursor = None;
                Ok(egress)
            }
            AdapterCommand::NewSession { native_root, model } => {
                self.reset_session_model(model.clone());
                self.begin_new_thread();
                let config = self
                    .mcp
                    .codex_config()
                    .map_err(|_| AdapterRuntimeError::LaunchUnavailable)?;
                self.request(|adapter, id| {
                    let root = adapter.project_root(native_root)?;
                    let request = adapter.start(id, &root, model.as_ref())?;
                    match config {
                        Some(config) => request.with_config(config).map_err(Into::into),
                        None => Ok(request),
                    }
                })
            }
            AdapterCommand::ResumeSession {
                external_session_id,
                native_root,
                model,
            } => {
                self.reset_session_model(model.clone());
                let config = self
                    .mcp
                    .codex_config()
                    .map_err(|_| AdapterRuntimeError::LaunchUnavailable)?;
                self.request(|adapter, id| {
                    let root = adapter.project_root(native_root)?;
                    let request =
                        adapter.resume(id, &external_session_id, &root, model.as_ref())?;
                    match config {
                        Some(config) => request.with_config(config).map_err(Into::into),
                        None => Ok(request),
                    }
                })
            }
            AdapterCommand::LoadSession {
                external_session_id,
            } => {
                self.reset_session_model(None);
                self.request(|adapter, id| adapter.read(id, &external_session_id))
            }
            AdapterCommand::CloseSession => self.request(CodexAdapter::close),
            AdapterCommand::Prompt {
                prompt,
                client_message_id,
                access_mode,
            } => {
                let egress = self.prompt_request(&prompt, &client_message_id, access_mode)?;
                self.finish_model_config_hydration();
                Ok(egress)
            }
            AdapterCommand::Steer {
                prompt,
                client_message_id,
            } => self.request(|adapter, id| adapter.steer(id, &prompt, &client_message_id)),
            AdapterCommand::Cancel => self.request_with_control(CodexAdapter::cancel, true),
            AdapterCommand::ResolvePermission {
                request_id,
                decision,
            } => self.resolve_later_permission(&request_id, &decision),
        };
        if let Ok(egress) = result.as_ref() {
            tracing::info!(
                jsonrpc_method = method,
                jsonrpc_request_id = ?egress.token().request_id(),
                "Codex ACP outbound request queued"
            );
        }
        result
    }

    fn cancel_permission(
        &mut self,
        request_id: &sage_acp_protocol::contract::SageServerRequestId,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let bytes = self
            .inner
            .cancelled_permission_response(request_id.as_str())
            .map_err(|_| AdapterRuntimeError::PermissionIntent)?;
        let frame = OutboundFrame::new(bytes).map_err(|_| AdapterRuntimeError::Frame)?;
        let external = ExternalId::new("permissionRequest", request_id.as_str())
            .map_err(|_| AdapterRuntimeError::PermissionIntent)?;
        Ok(AdapterEgress::new(
            frame,
            EgressToken::permission_cancel(external),
        ))
    }

    fn refusal_detail(&self) -> Option<crate::acp::bindings::adapter::RefusalDetail> {
        self.refusal_detail.clone()
    }
    fn ingest(
        &mut self,
        frame: &Frame,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.ingest_frame(frame, resources)
    }
    fn unfinished_replies(&mut self) -> Result<Vec<AdapterEvent>, AdapterRuntimeError> {
        self.snapshots.finish()
    }
    fn held_batch(&mut self) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        self.held.next_batch()
    }
    fn adopt_turn(
        &mut self,
        client_message_id: RequiredText<512>,
        _resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.adopt_native_turn(client_message_id)
    }
    fn harness_turn_authority(&self) -> Option<HarnessTurnAuthority> {
        self.native_turn_authority()
    }
    fn commit_mandatory_egress(&mut self, token: &EgressToken) -> Result<(), AdapterRuntimeError> {
        if let Some(request_id) = token.cancelled_permission_request() {
            return self
                .inner
                .advance_permission(request_id, ServerRequestState::Cancelled)
                .map_err(|_| AdapterRuntimeError::MandatoryDenyTeardown);
        }
        let Some((request_id, replay)) = token.deny_request() else {
            return Err(AdapterRuntimeError::EgressIntent);
        };
        if replay {
            return Ok(());
        }
        self.inner
            .advance_permission(request_id, ServerRequestState::DeclineCommitted)
            .map_err(|_| AdapterRuntimeError::MandatoryDenyTeardown)
    }

    fn resolve_egress(
        &mut self,
        token: EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        if let Some(request_id) = token.request_id() {
            if self.title_write(request_id, resolution) {
                return Ok(());
            }
            return self.resolve_request_egress(request_id, resolution);
        }
        if token.is_notification() {
            return match resolution {
                EgressResolution::QueueRejected
                | EgressResolution::WriteZeroBytes
                | EgressResolution::DeliveryUnknown => Err(AdapterRuntimeError::EgressIntent),
                EgressResolution::Queued | EgressResolution::Written => Ok(()),
            };
        }
        self.resolve_permission_egress(&token, resolution)
    }
}

mod browser_failure;
mod command_method;
mod native_turn;
mod permission_egress;
mod request_egress;
use command_method::command_method;
