use std::sync::mpsc;
use std::time::Instant;

use serde_json::{Value, json};

use sage_acp_core::{
    EnvelopeId, EnvelopeKind, FrameError, FrameWriteOutcome, IncrementalFrameDecoder,
    OutboundFrame, StdoutEndpoint, TreeExit,
};
use sage_acp_runtime::shared_host::LeaseSlot;
use sage_core::limits::LIMITS;

use super::host::{CodexSharedHost, HandshakeState};

const HOST_IO_JOIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

impl CodexSharedHost {
    pub(super) fn run_reader(&self, mut stdout: StdoutEndpoint) {
        let mut decoder = IncrementalFrameDecoder::new();
        let mut buf = [0_u8; 8 * 1024];
        let mut discard_until_newline = false;
        loop {
            let n = match stdout.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            let mut slice = &buf[..n];
            if discard_until_newline {
                let Some(pos) = slice.iter().position(|&b| b == b'\n') else {
                    continue;
                };
                discard_until_newline = false;
                slice = &slice[pos + 1..];
                if slice.is_empty() {
                    continue;
                }
            }
            let mut step = decoder.push_chunk(slice);
            loop {
                match step {
                    Ok(Some(frame)) => {
                        let Ok(value) = serde_json::from_slice::<Value>(frame.as_bytes()) else {
                            tracing::warn!(
                                bytes = frame.len(),
                                "Shared Codex host skipped malformed non-JSON stdout line"
                            );
                            if !decoder.has_pending_input() {
                                break;
                            }
                            step = decoder.drain_pending();
                            continue;
                        };
                        self.handle_inbound_value(value);
                    }
                    Ok(None) => {
                        if let Some(envelope) = decoder.take_unadmittable() {
                            match envelope.kind {
                                EnvelopeKind::Response => {
                                    if let Some(oversize_id) =
                                        envelope.id.as_ref().and_then(EnvelopeId::as_u64)
                                    {
                                        self.handle_oversize_reply(oversize_id);
                                    }
                                }
                                EnvelopeKind::Request => {
                                    if let Some(id_val) =
                                        envelope.id.as_ref().and_then(EnvelopeId::to_json_value)
                                    {
                                        self.write_values(vec![json!({
                                            "jsonrpc": "2.0",
                                            "id": id_val,
                                            "error": {
                                                "code": -32000,
                                                "message": "Request exceeded frame size limit"
                                            }
                                        })]);
                                    }
                                }
                                EnvelopeKind::Notification | EnvelopeKind::Malformed => {}
                            }
                        }
                    }
                    Err(
                        err @ (FrameError::InvalidUtf8
                        | FrameError::Nul
                        | FrameError::Oversize
                        | FrameError::UnexpectedDelimiter),
                    ) => {
                        tracing::warn!(
                            error = ?err,
                            "Shared Codex host recovered from corrupt stdout line without killing sibling chats"
                        );
                        decoder = IncrementalFrameDecoder::new();
                        discard_until_newline = !slice.ends_with(b"\n");
                        break;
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

    fn handle_inbound_value(&self, value: Value) {
        let mut to_send: Vec<(LeaseSlot, Vec<u8>)> = Vec::new();
        let replies;
        let fault;
        {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Ok(routed) = inner.router.inbound(value) else {
                return;
            };
            if let Some(host_reply) = routed.host
                && matches!(inner.handshake, HandshakeState::Pending)
            {
                if let Some(result) = host_reply.get("result").cloned() {
                    inner.router.set_handshake(result);
                    inner.handshake = HandshakeState::Ready;
                } else if let Some(err) = host_reply.get("error").cloned() {
                    inner.handshake = HandshakeState::Error(err);
                }
                self.cv.notify_all();
            }
            for (slot, val) in routed.deliveries {
                if let Ok(mut bytes) = serde_json::to_vec(&val) {
                    bytes.push(b'\n');
                    to_send.push((slot, bytes));
                }
            }
            replies = routed.replies;
            fault = routed.fault;
        }
        self.deliver_to_leases(to_send);
        self.write_values(replies);
        if let Some((fault_slot, err)) = fault {
            tracing::warn!(
                error = ?err,
                "Shared Codex host isolated lease fault during thread routing"
            );
            let (cleanup, _, _) =
                self.release_slot_inner(fault_slot, Some(TreeExit::ProtocolFailure));
            self.write_values(cleanup);
        }
    }

    fn handle_oversize_reply(&self, host_id: u64) {
        let mut to_send = Vec::new();
        let pad_len = (LIMITS.wire.frame_bytes as usize).saturating_add(64);
        {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Ok(routed) = inner.router.inbound(json!({"id": host_id, "result": {}})) else {
                return;
            };
            for (slot, val) in routed.deliveries {
                if let Some(orig_id) = val.get("id")
                    && let Ok(id_json) = serde_json::to_string(orig_id)
                {
                    let mut bytes = Vec::with_capacity(pad_len + 64);
                    bytes.extend_from_slice(b"{\"id\":");
                    bytes.extend_from_slice(id_json.as_bytes());
                    bytes.extend_from_slice(b",\"result\":{\"_oversize\":\"");
                    bytes.resize(bytes.len() + pad_len, b'x');
                    bytes.extend_from_slice(b"\"}}\n");
                    to_send.push((slot, bytes));
                }
            }
        }
        self.deliver_to_leases(to_send);
    }

    fn deliver_to_leases(&self, items: Vec<(LeaseSlot, Vec<u8>)>) {
        let mut overflowed = Vec::new();
        {
            let inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for (slot, bytes) in items {
                if let Some(tx) = inner.leases.get(&slot).and_then(|entry| entry.tx.as_ref())
                    && matches!(tx.try_send(bytes), Err(mpsc::TrySendError::Full(_)))
                {
                    overflowed.push(slot);
                }
            }
        }
        for slot in overflowed {
            let (cleanup, _, _) = self.release_slot_inner(slot, Some(TreeExit::ProtocolFailure));
            self.write_values(cleanup);
        }
    }

    fn mark_stream_failed(&self) {
        self.evict_from_pool();
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.dead = true;
        inner.poolable = false;
        if matches!(inner.handshake, HandshakeState::Pending) {
            inner.handshake = HandshakeState::Failed;
        }
        for entry in inner.leases.values_mut() {
            entry.tx = None;
        }
        self.cv.notify_all();
    }

    pub(super) fn mark_os_exited(&self, exit: TreeExit) {
        self.evict_from_pool();
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.os_exit = Some(exit);
        inner.dead = true;
        inner.poolable = false;
        if matches!(inner.handshake, HandshakeState::Pending) {
            inner.handshake = HandshakeState::Failed;
        }
        self.cv.notify_all();
    }

    pub(super) fn force_shutdown(&self, deadline: Instant) {
        self.evict_from_pool();
        self.close_stdin();
        let _ = self
            .os_control
            .request_termination(TreeExit::ParentShutdown);
        let claim_winner = {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.poolable = false;
            inner.tearing_down_os = true;
            if !inner.os_zero_claimed {
                inner.os_zero_claimed = true;
                true
            } else {
                false
            }
        };
        if claim_winner {
            let os_res = self.os_control.wait_zero_before(deadline);
            self.join_io_threads();
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.os_zero_result = Some(os_res.map(|(exit, _)| exit));
            self.cv.notify_all();
        }
    }

    pub(super) fn write_values(&self, values: Vec<Value>) {
        for value in values {
            if let Ok(bytes) = serde_json::to_vec(&value)
                && let Ok(frame) = OutboundFrame::new(bytes)
            {
                let _ = self.write_raw(&frame);
            }
        }
    }

    pub(super) fn write_raw(&self, frame: &OutboundFrame) -> FrameWriteOutcome {
        let mut guard = self
            .stdin
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .as_mut()
            .map_or(FrameWriteOutcome::ZeroByteFailure, |stdin| {
                stdin.write_frame(frame)
            })
    }

    pub(super) fn close_stdin(&self) {
        if let Some(mut stdin) = self
            .stdin
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            stdin.close();
        }
    }

    pub(super) fn evict_from_pool(&self) {
        if let Some(pool) = self.pool.upgrade() {
            pool.remove_host(&self.key, self.host_id);
        }
    }

    pub(super) fn join_io_threads(&self) {
        if let Some(mut thread) = self
            .reader_thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            let _ = thread.wait(HOST_IO_JOIN_TIMEOUT);
        }
        if let Some(mut thread) = self
            .watcher_thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            let _ = thread.wait(HOST_IO_JOIN_TIMEOUT);
        }
    }
}
