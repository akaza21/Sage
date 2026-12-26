use std::sync::mpsc;
use std::time::Instant;

use serde_json::{Value, json};

use sage_acp_core::{
    EnvelopeKind, FrameError, FrameWriteOutcome, IncrementalFrameDecoder, OutboundFrame,
    ScannedEnvelope, StdoutEndpoint, TreeExit, ZeroProcessToken,
};
use sage_acp_runtime::shared_host::LeaseSlot;
use sage_core::limits::LIMITS;
use sage_core::sync::lock;
use sage_process::error::LaunchError;

use super::host::{CodexSharedHost, HandshakeState, HostInner, json_line};

const HOST_IO_JOIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

impl CodexSharedHost {
    pub(super) fn run_reader(&self, mut stdout: StdoutEndpoint) {
        let mut decoder = IncrementalFrameDecoder::new();
        let mut buf = [0_u8; 8 * 1024];
        loop {
            let n = match stdout.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            let mut step = decoder.push_chunk(&buf[..n]);
            loop {
                match step {
                    Ok(Some(frame)) => match serde_json::from_slice(frame.as_bytes()) {
                        Ok(value) => self.handle_inbound_value(value),
                        Err(_) => tracing::warn!(
                            bytes = frame.len(),
                            "Shared Codex host skipped malformed non-JSON stdout line"
                        ),
                    },
                    Ok(None) => {
                        if let Some(envelope) = decoder.take_unadmittable() {
                            self.answer_unadmittable(&envelope);
                        }
                    }
                    Err(
                        error @ (FrameError::Nul
                        | FrameError::UnexpectedDelimiter
                        | FrameError::InvalidUtf8
                        | FrameError::Oversize),
                    ) => {
                        tracing::warn!(
                            ?error,
                            "Shared Codex host skipped corrupt stdout line while preserving buffered sibling frames"
                        );
                        if matches!(error, FrameError::Nul | FrameError::UnexpectedDelimiter) {
                            decoder.discard_current_line();
                        }
                    }
                    Err(_) => {
                        self.mark_stream_failed();
                        return;
                    }
                }
                if !decoder.has_pending_input() {
                    break;
                }
                step = decoder.drain_pending();
            }
        }
        let _ = decoder.finish();
        self.mark_stream_failed();
    }

    fn answer_unadmittable(&self, envelope: &ScannedEnvelope) {
        let Some(id) = &envelope.id else {
            return;
        };
        match envelope.kind {
            EnvelopeKind::Response => {
                if let Some(id) = id.as_u64() {
                    self.handle_oversize_reply(id);
                }
            }
            EnvelopeKind::Request => {
                if let Some(id) = id.to_json_value() {
                    self.write_value(&json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {
                            "code": -32000,
                            "message": "Request exceeded frame size limit"
                        }
                    }));
                }
            }
            EnvelopeKind::Notification | EnvelopeKind::Malformed => {}
        }
    }

    fn handle_inbound_value(&self, value: Value) {
        let routed = {
            let mut inner = lock(&self.inner);
            let Ok(mut routed) = inner.router.inbound(value) else {
                return;
            };
            if let Some(mut reply) = routed.host.take()
                && matches!(inner.handshake, HandshakeState::Pending)
            {
                if let Some(result) = reply.get_mut("result").map(Value::take) {
                    inner.router.set_handshake(result);
                    inner.handshake = HandshakeState::Ready;
                } else if let Some(error) = reply.get_mut("error").map(Value::take) {
                    inner.handshake = HandshakeState::Error(error);
                }
                self.cv.notify_all();
            }
            routed
        };
        let deliveries = routed.deliveries.iter().filter_map(|(slot, value)| {
            let droppable = matches!(
                value.get("method").and_then(Value::as_str),
                Some(
                    "item/commandExecution/outputDelta"
                        | "item/fileChange/outputDelta"
                        | "item/mcpToolCall/progress"
                )
            );
            Some((*slot, json_line(value)?, droppable))
        });
        self.deliver_to_leases(deliveries.collect());
        for reply in &routed.replies {
            self.write_value(reply);
        }
        if let Some((slot, error)) = routed.fault {
            tracing::warn!(
                ?error,
                "Shared Codex host isolated lease fault during thread routing"
            );
            self.release_slot(slot, TreeExit::ProtocolFailure);
        }
    }

    fn handle_oversize_reply(&self, host_id: u64) {
        let answer = json!({"id": host_id, "result": {}});
        let Ok(routed) = lock(&self.inner).router.inbound(answer) else {
            return;
        };
        let filler = "x".repeat((LIMITS.wire.frame_bytes as usize).saturating_add(64));
        let deliveries = routed.deliveries.iter().filter_map(|(slot, value)| {
            let id = value.get("id")?;
            let line = format!("{{\"id\":{id},\"result\":{{\"_oversize\":\"{filler}\"}}}}\n");
            Some((*slot, line.into_bytes(), false))
        });
        self.deliver_to_leases(deliveries.collect());
    }

    fn deliver_to_leases(&self, items: Vec<(LeaseSlot, Vec<u8>, bool)>) {
        let mut deferred: Vec<(LeaseSlot, mpsc::SyncSender<Vec<u8>>, Vec<u8>)> = Vec::new();
        {
            let inner = lock(&self.inner);
            for (slot, bytes, droppable) in items {
                let Some(tx) = inner.leases.get(&slot).and_then(|entry| entry.tx.as_ref()) else {
                    continue;
                };
                if let Err(mpsc::TrySendError::Full(unsent)) = tx.try_send(bytes)
                    && !droppable
                {
                    deferred.push((slot, tx.clone(), unsent));
                }
            }
        }
        let mut overflowed = Vec::new();
        for (slot, tx, mut unsent) in deferred {
            let deadline = Instant::now() + std::time::Duration::from_millis(500);
            loop {
                match tx.try_send(unsent) {
                    Ok(()) | Err(mpsc::TrySendError::Disconnected(_)) => break,
                    Err(mpsc::TrySendError::Full(bytes)) => {
                        if Instant::now() >= deadline {
                            tracing::warn!(
                                slot = ?slot,
                                "Shared Codex host lease queue remained full after 500ms; isolating lease"
                            );
                            overflowed.push(slot);
                            break;
                        }
                        unsent = bytes;
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                }
            }
        }
        for slot in overflowed {
            self.release_slot(slot, TreeExit::ProtocolFailure);
        }
    }

    fn mark_stream_failed(&self) {
        self.mark_dead(|inner| {
            for entry in inner.leases.values_mut() {
                entry.tx = None;
            }
        });
    }

    pub(super) fn mark_os_exited(&self, exit: TreeExit) {
        self.mark_dead(|inner| inner.os_exit = Some(exit));
    }

    fn mark_dead(&self, also: impl FnOnce(&mut HostInner)) {
        (self.evict)(self);
        let mut inner = lock(&self.inner);
        inner.dead = true;
        inner.poolable = false;
        if matches!(inner.handshake, HandshakeState::Pending) {
            inner.handshake = HandshakeState::Failed;
        }
        also(&mut inner);
        self.cv.notify_all();
    }

    pub(super) fn force_shutdown(&self, deadline: Instant) {
        (self.evict)(self);
        self.close_stdin();
        let _ = self
            .os_control
            .request_termination(TreeExit::ParentShutdown);
        {
            let mut inner = lock(&self.inner);
            inner.poolable = false;
            inner.tearing_down_os = true;
        }
        let _ = self.claim_os_zero(deadline);
    }

    pub(super) fn write_value(&self, value: &Value) {
        if let Ok(bytes) = serde_json::to_vec(value)
            && let Ok(frame) = OutboundFrame::new(bytes)
        {
            let _ = self.write_raw(&frame);
        }
    }

    pub(super) fn write_raw(&self, frame: &OutboundFrame) -> FrameWriteOutcome {
        lock(&self.stdin)
            .as_mut()
            .map_or(FrameWriteOutcome::ZeroByteFailure, |stdin| {
                stdin.write_frame(frame)
            })
    }

    pub(super) fn close_stdin(&self) {
        if let Some(mut stdin) = lock(&self.stdin).take() {
            stdin.close();
        }
    }

    fn join_io_threads(&self) {
        for thread in [&self.reader_thread, &self.watcher_thread] {
            if let Some(mut thread) = lock(thread).take() {
                let _ = thread.wait(HOST_IO_JOIN_TIMEOUT);
            }
        }
    }

    pub(super) fn claim_os_zero(
        &self,
        deadline: Instant,
    ) -> Option<Result<(TreeExit, ZeroProcessToken), LaunchError>> {
        if std::mem::replace(&mut lock(&self.inner).os_zero_claimed, true) {
            return None;
        }
        let zero = self.os_control.wait_zero_before(deadline);
        self.join_io_threads();
        let exit = zero.as_ref().map(|(exit, _)| *exit).map_err(|error| *error);
        lock(&self.inner).os_zero_result = Some(exit);
        self.cv.notify_all();
        Some(zero)
    }
}
