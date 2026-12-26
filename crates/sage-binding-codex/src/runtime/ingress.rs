use serde_json::{Value, json};

use super::*;
use crate::{
    child_transcript::{ChildTranscriptError, normalize_sessions_page, normalize_turns_page},
    incoming,
    state::{AdapterError, McpListAnswer, fork_reply, unbounded_mcp_list},
};
use sage_acp_core::{
    Frame, MessageFields, NativeRead, RefusalDetail, ResourceMapper, request_payload_digest,
};
use sage_acp_protocol::intent::ExternalId;

impl CodexRuntime {
    pub(super) fn recover_dense_frame(
        &mut self,
        frame: &Frame,
        error: sage_acp_core::StructuralError,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.last_rejection_note = None;
        if !error.is_density_overflow() {
            self.last_rejection_note =
                Some("incoming frame violated non-recoverable JSON structure constraint");
            return Err(AdapterRuntimeError::Frame);
        }
        if let Ok(batch) = self.discard_invalid_answer(frame) {
            return Ok(batch);
        }
        let (value, _) =
            sage_acp_core::compact_dense_frame(frame, error, &sage_acp_core::DenseSchema::CODEX)
                .ok_or_else(|| {
                    self.last_rejection_note =
                        Some("incoming frame failed strict dense compaction");
                    AdapterRuntimeError::Frame
                })?;
        let artifact_snapshot = self.snapshot_artifact_stream_frame(&value);
        let request_digest = sage_acp_core::request_value_digest(&value);
        let disposition = incoming::ingest_dense_value(
            &mut self.inner,
            value,
            frame.len(),
            resources,
            &self.declared_test_commands,
        )
        .map_err(|err| {
            self.last_rejection_note = Some(incoming::ingress_error_note(err));
            map_adapter(AdapterError::Ingress(err))
        })?;
        if let Some(snapshot) = artifact_snapshot.as_ref() {
            self.observe_artifact_stream_frame(&disposition, snapshot);
        }
        self.translate(disposition, request_digest)
    }

    pub(super) fn discard_invalid_answer(
        &mut self,
        frame: &Frame,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.last_rejection_note = None;
        let id = sage_acp_core::response_id_for_discard(frame).or_frame()?;
        if self.reject_title_response(id) {
            return one(AdapterEvent::Absorbed);
        }
        match self.inner.take_mcp_list_answer(id) {
            Some(McpListAnswer::Awaited) => {
                self.native_rpc_reply = Some(unbounded_mcp_list(frame.as_bytes()));
            }
            Some(McpListAnswer::RefreshAwaited) => {
                let reply = unbounded_mcp_list(frame.as_bytes());
                let updated = matches!(reply, NativeRpcReply::McpServers(_));
                let egress = self.finish_mcp_refresh(updated)?;
                return AdapterBatch::new(
                    vec![AdapterEvent::IgnoredLate],
                    egress.into_iter().collect(),
                );
            }
            Some(McpListAnswer::Abandoned) => {}
            None => return self.discard_invalid_model_page(id),
        }
        one(AdapterEvent::IgnoredLate)
    }

    pub(super) fn ingest_frame(
        &mut self,
        frame: &Frame,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.last_rejection_note = None;
        if self.poisoned {
            return Err(AdapterRuntimeError::Operation);
        }
        let value: Value = serde_json::from_slice(frame.as_bytes()).or_frame()?;
        if self.title_ingress(&value) {
            return one(AdapterEvent::Absorbed);
        }
        self.note_thread_settings(&value);
        if let Some(batch) = self.read_answer(&value, frame.as_bytes(), resources)? {
            return Ok(batch);
        }
        let disposition = ingest_disposition(
            &mut self.inner,
            frame,
            resources,
            &self.declared_test_commands,
        )
        .map_err(|err| {
            if let AdapterError::Ingress(ingress_err) = &err {
                self.last_rejection_note = Some(incoming::ingress_error_note(*ingress_err));
            }
            map_adapter(err)
        })?;
        if let IngressDisposition::Events(events) = &disposition
            && let Some(lost) = events.iter().find_map(|event| match event {
                IncomingEvent::TerminalReason(failure) if failure.lost_sign_in() => Some(failure),
                _ => None,
            })
        {
            self.refusal_detail = RefusalDetail::new(
                lost.message.as_ref().map(|message| message.as_str()),
                lost.remediation,
            );
            self.forget_streams();
            return Err(AdapterRuntimeError::SignInRequired);
        }
        self.record_browser_failure_diagnostic(&disposition, &value);
        self.observe_artifact_stream_frame(&disposition, &value);
        let request_digest = request_payload_digest(frame).or_frame()?;
        let batch = self.translate(disposition, request_digest)?;
        if !self.inner.take_deferred_interrupt() {
            return Ok(batch);
        }
        let (events, mut egress) = batch.into_parts();
        egress.push(self.request_with_control(CodexAdapter::cancel, true)?);
        AdapterBatch::new(events, egress)
    }

    fn note_thread_settings(&mut self, value: &Value) {
        let Some(result) = value.get("result") else {
            return;
        };
        let Some(id) = result.pointer("/thread/id") else {
            return;
        };
        let has_provider = result["modelProvider"].is_string();
        let has_cwd = result["cwd"].is_string();
        tracing::info!(has_provider, has_cwd, "Codex thread authority received");
        if id.is_string() && has_provider && has_cwd {
            self.title_settings = Some(json!({
                "model": result["model"],
                "modelProvider": result["modelProvider"],
                "cwd": result["cwd"]
            }));
        }
    }

    fn read_answer(
        &mut self,
        value: &Value,
        wire: &[u8],
        resources: &dyn ResourceMapper,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        let Some(id) = value.number("id").filter(|_| value.get("method").is_none()) else {
            return Ok(None);
        };
        if self.inner.fork_pending() == Some(id) {
            let reply = fork_reply(value, self.inner.bound_thread_id());
            self.inner.complete_fork(id).map_err(map_adapter)?;
            if let NativeRpcReply::Forked(thread) = &reply {
                self.inner.remember_fork(thread.clone());
            }
            return self.control_answered(reply).map(Some);
        }
        let released = value.get("result").is_some() && value.get("error").is_none();
        if (self.inner.fork_release_pending()).is_some_and(|(pending, _)| pending == id) {
            let release = (self.inner.complete_fork_release(id, released)).map_err(map_adapter)?;
            if release.archived {
                let id = self.next_id()?;
                let request =
                    (self.inner.unarchive_fork(id, release.background)).map_err(map_adapter)?;
                let unarchive = self.continuation(id, request.bytes)?;
                return AdapterBatch::new(vec![AdapterEvent::IgnoredLate], vec![unarchive])
                    .map(Some);
            }
            return if release.background {
                one(AdapterEvent::IgnoredLate)
            } else if released {
                self.control_answered(NativeRpcReply::Released)
            } else {
                self.control_answered(NativeRpcReply::Rejected)
            }
            .map(Some);
        }
        let answered = value.get("result").is_some() || value.get("error").is_some();
        if answered
            && (self.inner.is_child_read_tombstone(id) || self.inner.take_abandoned_read(id))
        {
            return one(AdapterEvent::IgnoredLate).map(Some);
        }
        let Some((_, read)) = self
            .inner
            .read_scope()
            .filter(|(pending, _)| *pending == id)
        else {
            return Ok(None);
        };
        let reply = if matches!(read, NativeRead::ImportableSessions { .. }) {
            normalize_sessions_page(wire, id).map(|page| {
                let listed = page.sessions.iter();
                self.inner
                    .remember_listed(listed.map(|session| session.thread_id.clone()));
                NativeRpcReply::SessionsPage(page)
            })
        } else {
            normalize_turns_page(wire, id, resources).map(NativeRpcReply::TurnsPage)
        };
        self.inner.complete_native_read(id).map_err(map_adapter)?;
        self.control_answered(reply.unwrap_or_else(|error| match error {
            ChildTranscriptError::Capacity => NativeRpcReply::TooLarge,
            ChildTranscriptError::Rejected | ChildTranscriptError::Malformed => {
                NativeRpcReply::Rejected
            }
        }))
        .map(Some)
    }

    pub(super) fn ingests_as_duplicate_terminals(
        &self,
        frames: &[Frame],
        resources: &dyn ResourceMapper,
    ) -> bool {
        if self.poisoned
            || self.title.as_ref().is_some_and(|t| !t.finished)
            || self.inner.fork_pending().is_some()
            || self.inner.fork_release_pending().is_some()
            || self.inner.child_read_pending()
            || self.inner.is_child_read_tombstone_id_active()
        {
            return false;
        }
        let mut probe = self.inner.clone();
        incoming::trial_read(|| {
            frames.iter().all(|frame| {
                is_turn_terminal(frame)
                    && matches!(
                        ingest_disposition(
                            &mut probe,
                            frame,
                            resources,
                            &self.declared_test_commands
                        ),
                        Ok(IngressDisposition::DuplicateTerminal)
                    )
                    && request_payload_digest(frame).is_ok()
                    && probe == self.inner
            })
        })
    }
}

fn is_turn_terminal(frame: &Frame) -> bool {
    serde_json::from_slice::<Value>(frame.as_bytes())
        .ok()
        .and_then(|value| value.get("method")?.as_str().map(|m| m == "turn/completed"))
        .unwrap_or(false)
}

fn ingest_disposition(
    inner: &mut CodexAdapter,
    frame: &Frame,
    resources: &dyn ResourceMapper,
    declarations: &DeclaredTestCommands,
) -> Result<IngressDisposition, AdapterError> {
    inner.ingest_with_declarations(frame.as_bytes(), resources, declarations)
}

impl CodexRuntime {
    pub(super) fn control_request(
        &mut self,
        control: &sage_acp_protocol::session_control::SessionControl,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        use sage_acp_protocol::session_control::SessionControl;
        self.native_rpc_reply = None;
        match control {
            SessionControl::UndoTurn { turn_id } => {
                self.request(|adapter, id| adapter.revert(id, turn_id.as_str()))
            }
            SessionControl::RewindConversation { before } => {
                let native = before
                    .native_turn_id
                    .as_ref()
                    .ok_or(AdapterRuntimeError::UnsupportedCommand)?;
                self.request(|adapter, id| adapter.rewind_at(id, native.as_str()))
            }
            SessionControl::ReadMcpServers
            | SessionControl::ReloadMcpServers
            | SessionControl::SignInMcpServer { .. } => {
                self.request(|adapter, id| adapter.mcp_request(id, control))
            }
            SessionControl::ForkAt { target } => {
                let native = target
                    .inclusive_native_turn_id
                    .as_ref()
                    .ok_or(AdapterRuntimeError::UnsupportedCommand)?;
                self.fork_request(Some(native.as_str()))
            }
            SessionControl::RewindFiles { .. }
            | SessionControl::StopActivity { .. }
            | SessionControl::SetTitle { .. }
            | SessionControl::ReconnectMcpServer { .. } => {
                Err(AdapterRuntimeError::UnsupportedCommand)
            }
        }
    }

    pub(super) fn answered_undo(
        &mut self,
        control: &sage_acp_protocol::session_control::SessionControl,
    ) -> bool {
        use NativeRpcReply;
        use sage_acp_protocol::{contract::SafeText, session_control::SessionControl};
        self.native_rpc_reply = Some(match control {
            SessionControl::UndoTurn { turn_id } if self.inner.reverted(turn_id.as_str()) => {
                NativeRpcReply::Controlled(None)
            }
            SessionControl::RewindConversation { before } if before.native_turn_id.is_none() => {
                NativeRpcReply::ControlRefused(
                    SafeText::new("controlSummary", sage_acp_core::OLDER_MESSAGES).ok(),
                )
            }
            _ => return false,
        });
        true
    }

    pub(super) fn fork_request(
        &mut self,
        before: Option<&str>,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.native_rpc_reply = None;
        if self.inner.fork_ledger_full() {
            return Err(AdapterRuntimeError::BatchCount);
        }
        self.request(|adapter, id| adapter.fork(id, before))
    }

    pub(super) fn release_fork_request(
        &mut self,
        fork: &ExternalId,
        committed: bool,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.native_rpc_reply = None;
        if self.inner.queue_fork_release(fork.as_str(), !committed) {
            self.native_rpc_reply = Some(NativeRpcReply::Released);
            return Ok(None);
        }
        self.request(|adapter, id| adapter.release_fork(id, fork.as_str(), !committed))
            .map(Some)
    }

    pub(super) fn defer_fork_release_request(
        &mut self,
        fork: &ExternalId,
        committed: bool,
    ) -> bool {
        let deferred = self.inner.defer_fork_release(fork.as_str(), !committed);
        if deferred {
            self.native_rpc_reply = Some(NativeRpcReply::Released);
        }
        deferred
    }

    pub(super) fn deferred_fork_release_request(
        &mut self,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        if !self.inner.has_deferred_fork_release() {
            return Ok(None);
        }
        self.request(CodexAdapter::next_deferred_fork_release)
            .map(Some)
    }
}
