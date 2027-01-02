//! Per-connection remote terminal stream forwarding with exact `last_sent_seq` init (`#1418`).

use std::sync::Arc;

use sage_host_protocol::wire_turbo::BIN_TAG_TERMINAL_DATA;
use sage_host_runtime::PtyAttachmentGuard;
use sage_host_runtime::backend::TerminalStreamEvent;
use tokio::sync::broadcast;

use crate::byte_queue::ByteBoundedSender;
use crate::daemon_lanes::{OutboundFrame, encode_stream_outbound_frame};
use crate::daemon_queue::DaemonState;

pub(crate) struct PendingTerminalForward {
    pub(crate) handle: u64,
    pub(crate) initial_last_seq: u64,
    pub(crate) missed: Vec<(u64, Vec<u8>)>,
    pub(crate) gap: bool,
    pub(crate) rx: broadcast::Receiver<TerminalStreamEvent>,
    pub(crate) guard: PtyAttachmentGuard,
}

async fn send_terminal_frame(
    term_tx: &ByteBoundedSender<OutboundFrame>,
    handle: u64,
    stream_seq: u64,
    chunk: Vec<u8>,
    allow_binary_streams: bool,
) -> bool {
    let Some(outbound) = encode_stream_outbound_frame(
        BIN_TAG_TERMINAL_DATA,
        handle,
        stream_seq,
        chunk,
        allow_binary_streams,
    ) else {
        return true;
    };
    let len = outbound.byte_len();
    term_tx.send(outbound, len).await.is_ok()
}

pub(crate) async fn forward_terminal_stream(
    state: Arc<DaemonState>,
    mut pending: PendingTerminalForward,
    term_tx: ByteBoundedSender<OutboundFrame>,
    allow_binary_streams: bool,
) {
    let _attach_guard = pending.guard;
    let handle = pending.handle;
    let mut last_sent_seq = pending.initial_last_seq;
    if pending.gap {
        let notice =
            b"\r\n\x1b[2m[terminal reconnected; earlier output omitted]\x1b[0m\r\n".to_vec();
        if !send_terminal_frame(&term_tx, handle, 0, notice, allow_binary_streams).await {
            return;
        }
    }
    for (stream_seq, chunk) in pending.missed {
        if stream_seq <= last_sent_seq {
            continue;
        }
        last_sent_seq = stream_seq;
        if !send_terminal_frame(&term_tx, handle, stream_seq, chunk, allow_binary_streams).await {
            return;
        }
    }
    loop {
        let next = tokio::select! {
            biased;
            () = term_tx.closed() => break,
            res = pending.rx.recv() => res,
        };
        match next {
            Ok(TerminalStreamEvent::Data { stream_seq, chunk }) => {
                if stream_seq <= last_sent_seq {
                    continue;
                }
                last_sent_seq = stream_seq;
                if !send_terminal_frame(&term_tx, handle, stream_seq, chunk, allow_binary_streams)
                    .await
                {
                    break;
                }
            }
            Ok(TerminalStreamEvent::Ended) | Err(broadcast::error::RecvError::Closed) => break,
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                tracing::warn!(handle, skipped, "PTY broadcast lagged; resyncing tail");
                let notice = format!(
                    "\r\n\x1b[2m[terminal output lagged; {skipped} chunks omitted — redrawing recent output]\x1b[0m\r\n"
                );
                if !send_terminal_frame(
                    &term_tx,
                    handle,
                    last_sent_seq,
                    notice.into_bytes(),
                    allow_binary_streams,
                )
                .await
                {
                    break;
                }
                if let Some((snap_seq, snap_chunk)) =
                    state.engine.snapshot_remote_terminal_tail(handle)
                {
                    last_sent_seq = last_sent_seq.max(snap_seq);
                    if !send_terminal_frame(
                        &term_tx,
                        handle,
                        snap_seq,
                        snap_chunk,
                        allow_binary_streams,
                    )
                    .await
                    {
                        break;
                    }
                }
            }
        }
    }
}
