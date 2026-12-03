use super::super::state::{AdapterError, McpListAnswer, unbounded_mcp_list};
use super::*;
use crate::acp::bindings::adapter::{RefusalDetail, ResourceMapper};
use crate::acp::transport::{Frame, request_payload_digest};
use sage_acp_protocol::intent::ExternalId;

impl CodexRuntime {
    pub(super) fn recover_dense_frame(
        &mut self,
        frame: &Frame,
        error: crate::acp::transport::StructuralError,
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
        let value: serde_json::Value = serde_json::from_slice(frame.as_bytes()).map_err(|_| {
            self.last_rejection_note = Some("incoming frame is not valid JSON");
            AdapterRuntimeError::Frame
        })?;
        let artifact_snapshot = self.snapshot_artifact_stream_frame(&value);
        let request_digest = crate::acp::transport::request_value_digest(&value);
        let disposition = super::super::incoming::ingest_dense_value(
            &mut self.inner,
            value,
            frame.len(),
            &MapperBridge(resources),
            &self.declared_test_commands,
        )
        .map_err(|err| {
            self.last_rejection_note = Some(super::super::incoming::ingress_error_note(err));
            map_adapter(AdapterError::Ingress(err))
        })?;
        if let Some(snapshot) = artifact_snapshot.as_ref() {
            self.observe_artifact_stream_frame(&disposition, snapshot);
        }
        self.translate(disposition, request_digest)
    }

    /// A response past the structural bounds every frame is held to. Only
    /// an auxiliary title, MCP list, model page or fork answer may be one;
    /// any other fails the session.
    pub(super) fn discard_invalid_answer(
        &mut self,
        frame: &Frame,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.last_rejection_note = None;
        let id = crate::acp::bindings::adapter::response_id_for_discard(frame)
            .ok_or(AdapterRuntimeError::Frame)?;
        if self.reject_title_response(id) {
            return super::support::one(AdapterEvent::Absorbed);
        }
        match self.inner.take_mcp_list_answer(id) {
            Some(McpListAnswer::Awaited) => {
                self.native_rpc_reply = Some(unbounded_mcp_list(frame.as_bytes()));
            }
            Some(McpListAnswer::RefreshAwaited) => {
                let reply = unbounded_mcp_list(frame.as_bytes());
                let updated = matches!(reply, crate::acp::goal::NativeRpcReply::McpServers(_));
                let egress = self
                    .finish_mcp_refresh_egress(updated)?
                    .into_iter()
                    .collect();
                return AdapterBatch::new(vec![AdapterEvent::IgnoredLate], egress);
            }
            Some(McpListAnswer::Abandoned | McpListAnswer::RefreshAbandoned) => {}
            None => return self.discard_invalid_model_page(id),
        }
        super::support::one(AdapterEvent::IgnoredLate)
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
        let value: serde_json::Value =
            serde_json::from_slice(frame.as_bytes()).map_err(|_| AdapterRuntimeError::Frame)?;
        if self.title_ingress(&value) {
            return one(AdapterEvent::Absorbed);
        }
        if let Some(result) = value.get("result")
            && result.pointer("/thread/id").is_some()
        {
            tracing::info!(
                has_provider = result["modelProvider"].is_string(),
                has_cwd = result["cwd"].is_string(),
                "Codex thread authority received"
            );
        }
        if let Some(result) = value.get("result")
            && result
                .pointer("/thread/id")
                .and_then(serde_json::Value::as_str)
                .is_some()
            && result["modelProvider"].is_string()
            && result["cwd"].is_string()
        {
            self.title_settings = Some(
                serde_json::json!({"model":result["model"],"modelProvider":result["modelProvider"],"cwd":result["cwd"]}),
            );
        }
        if let Some(pending) = self.inner.fork_pending() {
            let value: serde_json::Value =
                serde_json::from_slice(frame.as_bytes()).map_err(|_| AdapterRuntimeError::Frame)?;
            if value.get("id").and_then(serde_json::Value::as_u64) == Some(pending)
                && value.get("method").is_none()
            {
                let reply = super::super::state::fork_reply(&value, self.inner.bound_thread_id());
                self.inner.complete_fork(pending).map_err(map_adapter)?;
                if let crate::acp::goal::NativeRpcReply::Forked(thread) = &reply {
                    self.inner.remember_fork(thread.clone());
                }
                self.native_rpc_reply = Some(reply);
                return one(AdapterEvent::IgnoredLate);
            }
        }
        if let Some((pending, _)) = self.inner.fork_release_pending() {
            let value: serde_json::Value =
                serde_json::from_slice(frame.as_bytes()).map_err(|_| AdapterRuntimeError::Frame)?;
            if value.get("id").and_then(serde_json::Value::as_u64) == Some(pending)
                && value.get("method").is_none()
            {
                let released = value.get("result").is_some() && value.get("error").is_none();
                let background = self
                    .inner
                    .complete_fork_release(pending, released)
                    .map_err(map_adapter)?;
                // A deferred release has no waiter; it never answers an RPC.
                if !background {
                    self.native_rpc_reply = Some(if released {
                        crate::acp::goal::NativeRpcReply::Released
                    } else {
                        crate::acp::goal::NativeRpcReply::Rejected
                    });
                }
                return one(AdapterEvent::IgnoredLate);
            }
        }
        if self.inner.child_read_pending() || self.inner.is_child_read_tombstone_id_active() {
            let value: serde_json::Value =
                serde_json::from_slice(frame.as_bytes()).map_err(|_| AdapterRuntimeError::Frame)?;
            if let Some(id) = value.get("id").and_then(serde_json::Value::as_u64) {
                let response = value.get("method").is_none()
                    && (value.get("result").is_some() || value.get("error").is_some());
                if response
                    && (self.inner.is_child_read_tombstone(id)
                        || self.inner.take_abandoned_read(id))
                {
                    return one(AdapterEvent::IgnoredLate);
                }
                if let Some((pending, read)) = self.inner.read_scope()
                    && id == pending
                {
                    use super::super::child_transcript::{
                        ChildTranscriptError, normalize_sessions_page, normalize_turns_page,
                    };
                    use crate::acp::goal::{NativeRead, NativeRpcReply};
                    let wire = frame.as_bytes();
                    let reply = if matches!(read, NativeRead::ImportableSessions { .. }) {
                        normalize_sessions_page(wire, id).map(|page| {
                            self.inner.remember_listed(
                                page.sessions
                                    .iter()
                                    .map(|session| session.thread_id.clone()),
                            );
                            NativeRpcReply::SessionsPage(page)
                        })
                    } else {
                        normalize_turns_page(wire, id, resources).map(NativeRpcReply::TurnsPage)
                    };
                    let reply = match reply {
                        Ok(reply) => reply,
                        Err(ChildTranscriptError::Capacity) => NativeRpcReply::TooLarge,
                        // The reply answered the read: a bad history ends
                        // only the read, never this runtime's chat.
                        Err(ChildTranscriptError::Rejected | ChildTranscriptError::Malformed) => {
                            NativeRpcReply::Rejected
                        }
                    };
                    self.inner.complete_native_read(id).map_err(map_adapter)?;
                    self.native_rpc_reply = Some(reply);
                    return one(AdapterEvent::IgnoredLate);
                }
            }
        }
        let disposition = ingest_disposition(
            &mut self.inner,
            frame,
            resources,
            &self.declared_test_commands,
        )
        .map_err(|err| {
            if let AdapterError::Ingress(ingress_err) = &err {
                self.last_rejection_note =
                    Some(super::super::incoming::ingress_error_note(*ingress_err));
            }
            map_adapter(err)
        })?;
        // A sign-in lost mid-turn is the shared refusal: the pump fails the
        // Turn as not signed in and the session stays open for a new sign-in.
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
            self.snapshots.clear();
            self.artifact_stream.clear();
            return Err(AdapterRuntimeError::SignInRequired);
        }
        self.record_browser_failure_diagnostic(&disposition, frame.as_bytes());
        self.observe_artifact_stream_frame(&disposition, &value);
        let request_digest =
            request_payload_digest(frame).map_err(|_| AdapterRuntimeError::Frame)?;
        let batch = self.translate(disposition, request_digest)?;
        if !self.inner.take_deferred_interrupt() {
            return Ok(batch);
        }
        let (events, mut egress) = batch.into_parts();
        egress.push(self.request_with_control(CodexAdapter::cancel, true)?);
        AdapterBatch::new(events, egress)
    }

    /// Only a repeated `turn/completed` counts: a repeated item terminal
    /// also reads as DuplicateTerminal, but it is not a Turn boundary. A
    /// DuplicateTerminal outcome alone is not enough: a late reply can read
    /// as one while it settles a pending RPC. While a native RPC reply
    /// is pending, `ingest_frame` may consume a frame before that ingestion,
    /// so the probe answers false.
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
        super::super::incoming::trial_read(|| {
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

/// Checked before the trial read, so no other frame is mapped or diffed by the
/// probe.
fn is_turn_terminal(frame: &Frame) -> bool {
    serde_json::from_slice::<serde_json::Value>(frame.as_bytes())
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
    inner.ingest_with_declarations(frame.as_bytes(), &MapperBridge(resources), declarations)
}

impl CodexRuntime {
    /// Undo removes the latest Turn from Codex's history, a rewind any
    /// Turn with its native id and every later one; files stay.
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
            // The fork keeps the copied Turns' native ids; Sage keys them
            // per session, so the source and the fork never share one.
            SessionControl::ForkAt { target } => {
                let native = target
                    .native_turn_id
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

    /// An undo of the Turn Codex already reverted is confirmed again, so a
    /// revert whose record Sage lost can still be recorded. A rewind target
    /// without a stored native id is refused here: a prompt's position in
    /// the thread is never a Codex Turn.
    pub(super) fn answered_undo(
        &mut self,
        control: &sage_acp_protocol::session_control::SessionControl,
    ) -> bool {
        use crate::acp::goal::NativeRpcReply;
        use sage_acp_protocol::{contract::SafeText, session_control::SessionControl};
        self.native_rpc_reply = Some(match control {
            SessionControl::UndoTurn { turn_id } if self.inner.reverted(turn_id.as_str()) => {
                NativeRpcReply::Controlled(None)
            }
            SessionControl::RewindConversation { before } if before.native_turn_id.is_none() => {
                NativeRpcReply::ControlRefused(
                    SafeText::new("controlSummary", crate::acp::store::rewind::OLDER_MESSAGES).ok(),
                )
            }
            _ => return false,
        });
        true
    }

    /// A full fork ledger is a capacity refusal (BatchCount) the service turns
    /// into a reason the user can act on.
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
        // A deferred release holds the release slot: this one is wanted for
        // the next idle moment and the caller is answered now.
        if self.inner.queue_fork_release(fork.as_str(), !committed) {
            self.native_rpc_reply = Some(crate::acp::goal::NativeRpcReply::Released);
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
            self.native_rpc_reply = Some(crate::acp::goal::NativeRpcReply::Released);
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
