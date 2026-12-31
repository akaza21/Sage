//! Automatic remote PTY stream re-attach after a transport reconnect (`#1414`, `#1418`).

use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};

use sage_host_protocol::frame::{RpcLane, WireFrame};
use sage_host_protocol::rpc::{
    HostRequest, HostResponse, HostRpcError, TerminalOpRequest, TerminalOpResponse,
};
use sage_host_runtime::backend::TerminalStreamEvent;
use tokio::sync::oneshot;
use tokio::time::Instant;

use crate::session_wire::{InFlightEntry, MuxInner};

pub(crate) fn spawn_reattach_active_terminals(inner: &Arc<MuxInner>) {
    let handles: Vec<(u64, u64)> = {
        let keys: Vec<u64> = inner
            .terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .copied()
            .collect();
        let seqs = inner
            .terminal_seqs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        keys.into_iter()
            .map(|h| (h, seqs.get(&h).copied().unwrap_or(0)))
            .collect()
    };
    if handles.is_empty() {
        return;
    }
    let Some(reply_tx) = inner
        .senders
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|s| s.reply_tx.clone())
    else {
        return;
    };
    let inner_c = Arc::clone(inner);
    tokio::spawn(async move {
        for (handle, last_stream_seq) in handles {
            let req_id = inner_c.next_req_id.fetch_add(1, Ordering::AcqRel);
            let (tx, rx) = oneshot::channel();
            let now = Instant::now();
            inner_c
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(
                    req_id,
                    InFlightEntry {
                        tx,
                        method: "terminalOp.attach",
                        action_id: None,
                        started_at: now,
                        enqueued_at: Some(now),
                    },
                );
            let frame = WireFrame::rpc_request(
                req_id,
                RpcLane::Reply,
                HostRequest::TerminalOp(TerminalOpRequest::Attach {
                    handle,
                    last_stream_seq,
                }),
            );
            if reply_tx.send(frame).await.is_err() {
                inner_c
                    .in_flight
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&req_id);
                break;
            }
            match rx.await {
                Ok(Ok(HostResponse::TerminalOp(TerminalOpResponse::Attached {
                    latest_stream_seq,
                    ..
                }))) => {
                    inner_c
                        .terminal_seqs
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .entry(handle)
                        .and_modify(|s| *s = (*s).max(latest_stream_seq))
                        .or_insert(latest_stream_seq);
                }
                Ok(Err(HostRpcError::NotFound { .. })) => {
                    inner_c
                        .terminal_seqs
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&handle);
                    inner_c
                        .terminal_write_seqs
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&handle);
                    if let Some(term_tx) = inner_c
                        .terminals
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&handle)
                    {
                        let _ = term_tx.send(TerminalStreamEvent::Ended);
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    });
}
