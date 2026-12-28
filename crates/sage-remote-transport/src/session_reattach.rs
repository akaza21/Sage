//! Remote PTY streams that go on after a transport reconnect or in the next session.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};

use sage_core::sync::lock;
use sage_host_protocol::frame::{RpcLane, WireFrame};
use sage_host_protocol::rpc::{HostRequest, HostRpcError, TerminalOpRequest};
use sage_host_runtime::backend::TerminalStreamEvent;
use tokio::sync::{broadcast, oneshot};

use crate::session_mux::RemoteHostSession;
use crate::session_wire::MuxInner;

/// The open terminals of a session, by handle, with the last output each one has had.
pub type OpenTerminals = HashMap<u64, (broadcast::Sender<TerminalStreamEvent>, u64)>;

impl RemoteHostSession {
    pub fn release_terminals(&self) -> OpenTerminals {
        let seqs = std::mem::take(&mut *lock(&self.inner.terminal_seqs));
        let terminals = std::mem::take(&mut *lock(&self.inner.terminals));
        let with_seq = |(handle, tx)| (handle, (tx, seqs.get(&handle).copied().unwrap_or(0)));
        terminals.into_iter().map(with_seq).collect()
    }

    pub fn take_over_terminals(&self, terminals: OpenTerminals) {
        for (handle, (tx, seq)) in terminals {
            lock(&self.inner.terminal_seqs).insert(handle, seq);
            lock(&self.inner.terminals).insert(handle, tx);
        }
        let _in_runtime = self.tokio_handle.enter();
        spawn_reattach_active_terminals(&self.inner);
    }

    pub fn forget_terminal(&self, handle: u64) {
        lock(&self.inner.terminals).remove(&handle);
        lock(&self.inner.terminal_seqs).remove(&handle);
    }
}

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
            inner_c
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(req_id, tx);
            let frame = WireFrame::RpcRequest {
                req_id,
                lane: RpcLane::Reply,
                payload: HostRequest::TerminalOp(TerminalOpRequest::Attach {
                    handle,
                    last_stream_seq,
                }),
            };
            if reply_tx.send(frame).await.is_err() {
                inner_c
                    .in_flight
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&req_id);
                break;
            }
            if let Ok(Err(HostRpcError::NotFound { .. })) = rx.await {
                inner_c
                    .terminal_seqs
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
        }
    });
}
