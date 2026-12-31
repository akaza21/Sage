//! Open terminals of a session, negotiated `WriteBatch` input (`#1417`), decoupled coalesced
//! `Resize`, and reliable batched terminal credit replenishment (`#1418`).

use std::collections::HashMap;
use std::sync::{Arc, PoisonError};

use sage_core::sync::lock;
use sage_host_protocol::frame::WireFrame;
use sage_host_protocol::rpc::{
    HostRequest, HostRpcError, MAX_REMOTE_WRITE_BATCH_BYTES, TerminalOpRequest,
};
use sage_host_runtime::backend::{HostBackend, TerminalStreamEvent};
use tokio::sync::{broadcast, watch};

use crate::session_mux::RemoteHostSession;
use crate::session_reattach::spawn_reattach_active_terminals;

pub use crate::session_terminal_types::{
    LEGACY_TERMINAL_WRITE_CHUNK_BYTES, TERMINAL_CREDIT_BATCH_BYTES, TerminalResizeSender,
    next_utf8_safe_slice,
};

/// The open terminals of a session, by handle, with the last output each one has had.
pub type OpenTerminals = HashMap<u64, (broadcast::Sender<TerminalStreamEvent>, u64)>;

/// Accumulates received remote PTY output bytes and replenishes credits reliably on `control_tx`
/// without dropping credits on backpressure (`#1418`).
pub struct TerminalCreditBatcher {
    session: Arc<RemoteHostSession>,
    handle: u64,
    unacked: u32,
    threshold: u32,
}

impl TerminalCreditBatcher {
    pub fn new(session: Arc<RemoteHostSession>, handle: u64) -> Self {
        Self {
            session,
            handle,
            unacked: 0,
            threshold: TERMINAL_CREDIT_BATCH_BYTES,
        }
    }

    pub fn unacked_bytes(&self) -> u32 {
        self.unacked
    }

    pub async fn note_received(&mut self, bytes: usize) -> Result<(), HostRpcError> {
        let delta = u32::try_from(bytes).unwrap_or(u32::MAX);
        self.unacked = self.unacked.saturating_add(delta);
        if self.unacked >= self.threshold {
            self.flush().await?;
        }
        Ok(())
    }

    pub async fn flush(&mut self) -> Result<(), HostRpcError> {
        if self.unacked == 0 {
            return Ok(());
        }
        let amount = self.unacked;
        self.session
            .add_terminal_credit_reliable(self.handle, amount)
            .await?;
        self.unacked = self.unacked.saturating_sub(amount);
        Ok(())
    }
}

impl RemoteHostSession {
    pub fn release_terminals(&self) -> OpenTerminals {
        let seqs = std::mem::take(&mut *lock(&self.inner.terminal_seqs));
        let terminals = std::mem::take(&mut *lock(&self.inner.terminals));
        lock(&self.inner.terminal_write_seqs).clear();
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
        lock(&self.inner.terminal_write_seqs).remove(&handle);
    }

    /// Seeds the last acknowledged terminal stream sequence (used on attach/reconnect, `#1418`).
    pub fn seed_terminal_seq(&self, handle: u64, last_stream_seq: u64) {
        lock(&self.inner.terminal_seqs)
            .entry(handle)
            .and_modify(|s| *s = (*s).max(last_stream_seq))
            .or_insert(last_stream_seq);
    }

    pub fn last_terminal_seq(&self, handle: u64) -> u64 {
        lock(&self.inner.terminal_seqs)
            .get(&handle)
            .copied()
            .unwrap_or(0)
    }

    pub fn next_terminal_write_seq(&self, handle: u64) -> u64 {
        let mut seqs = lock(&self.inner.terminal_write_seqs);
        let entry = seqs.entry(handle).or_insert(0);
        *entry = entry.saturating_add(1);
        *entry
    }

    /// Sends ordered terminal input using negotiated `TerminalOpRequest::WriteBatch` (up to 64 KiB
    /// UTF-8-aligned batches) or legacy 4 KiB `TerminalOpRequest::Write` fallback (`#1417`).
    pub async fn write_terminal_input(
        &self,
        client_id: &str,
        handle: u64,
        data: &[u8],
    ) -> Result<usize, HostRpcError> {
        if data.is_empty() {
            return Ok(0);
        }
        let use_batch = self.capabilities().terminal_write_batch;
        let max_chunk = if use_batch {
            MAX_REMOTE_WRITE_BATCH_BYTES
        } else {
            crate::session_terminal_types::LEGACY_TERMINAL_WRITE_CHUNK_BYTES
        };
        let mut offset = 0_usize;
        let mut rpc_rounds = 0_usize;
        while offset < data.len() {
            let chunk =
                crate::session_terminal_types::next_utf8_safe_slice(&data[offset..], max_chunk);
            let req = if use_batch {
                let seq = self.next_terminal_write_seq(handle);
                HostRequest::TerminalOp(TerminalOpRequest::WriteBatch {
                    handle,
                    seq,
                    data: chunk.to_vec(),
                })
            } else {
                HostRequest::TerminalOp(TerminalOpRequest::Write {
                    handle,
                    data: chunk.to_vec(),
                })
            };
            self.call(client_id, req).await?;
            rpc_rounds += 1;
            offset += chunk.len();
        }
        Ok(rpc_rounds)
    }

    /// Spawns a decoupled, watch-coalesced resize sender that dispatches `TerminalOpRequest::Resize`
    /// on `RpcLane::Control` without blocking behind bulk writes (`#1417`).
    pub fn spawn_terminal_resize_coalescer(
        self: &Arc<Self>,
        client_id: impl Into<String>,
        handle: u64,
    ) -> crate::session_terminal_types::TerminalResizeSender {
        let (tx, mut rx) = watch::channel::<Option<(u16, u16)>>(None);
        let session = Arc::clone(self);
        let client_id = client_id.into();
        let task = self.tokio_handle.spawn(async move {
            let mut last_sent: Option<(u16, u16)> = None;
            loop {
                let desired = *rx.borrow_and_update();
                if let Some((cols, rows)) = desired
                    && last_sent != Some((cols, rows))
                {
                    let req =
                        HostRequest::TerminalOp(TerminalOpRequest::Resize { handle, cols, rows });
                    if session.call(&client_id, req).await.is_ok() {
                        last_sent = Some((cols, rows));
                    }
                    continue;
                }
                if rx.changed().await.is_err() {
                    break;
                }
            }
        });
        crate::session_terminal_types::TerminalResizeSender::from_parts(tx, task)
    }

    /// Reliably awaits `control_tx` capacity to replenish terminal flow-control credit (`#1418`).
    pub async fn add_terminal_credit_reliable(
        &self,
        handle: u64,
        add_bytes: u32,
    ) -> Result<(), HostRpcError> {
        if add_bytes == 0 {
            return Ok(());
        }
        let control_tx = self
            .inner
            .senders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|s| s.control_tx.clone())
            .ok_or_else(|| HostRpcError::Disconnected {
                message: "remote host not connected".into(),
            })?;
        control_tx
            .send(WireFrame::TerminalCredit { handle, add_bytes })
            .await
            .map_err(|_| HostRpcError::Disconnected {
                message: "control queue closed".into(),
            })?;
        self.inner.terminal_flow.record_credit_sent(add_bytes);
        Ok(())
    }
}
