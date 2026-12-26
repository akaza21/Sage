//! Multiplexed loopback tunnels over `WireFrame::TunnelData` (empty = EOF) and
//! `WireFrame::TunnelCredit` (`262_144` byte window), with `CloseTunnel` on drop.

use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, PoisonError};
use std::task::{Context, Poll};

use sage_host_protocol::frame::{RpcLane, WireFrame};
use sage_host_protocol::rpc::HostRequest;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::TransportError;
use crate::session_tunnel_entry::{MAX_TUNNEL_CREDIT, TUNNEL_CREDIT_WINDOW, TunnelEntry};
use crate::session_wire::MuxInner;
use crate::socks_proxy::BoxedTunnelStream;

const CREDIT_REPLENISH_THRESHOLD: u32 = 32_768;
const WRITE_CHUNK_BYTES: usize = 32_768;

impl MuxInner {
    pub(crate) fn pre_register_tunnel(&self, tunnel_id: u64) {
        self.tunnels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(tunnel_id)
            .or_insert_with(TunnelEntry::new);
    }

    pub(crate) fn route_tunnel_data(&self, tunnel_id: u64, chunk: Vec<u8>) {
        let is_eof = chunk.is_empty();
        let entry = self
            .tunnels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&tunnel_id)
            .cloned();
        let Some(entry) = entry else { return };
        if (entry.inbound_tx.try_send(chunk).is_err() || is_eof)
            && let Some(removed) = self
                .tunnels
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&tunnel_id)
        {
            removed.close_signal();
        }
    }

    pub(crate) fn route_tunnel_credit(&self, tunnel_id: u64, add_bytes: u32) {
        if add_bytes == 0 {
            return;
        }
        let entry = self
            .tunnels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&tunnel_id)
            .cloned();
        let Some(entry) = entry else { return };
        let mut cur = entry.outbound_credit.load(Ordering::Acquire);
        loop {
            let next = cur
                .saturating_add(u64::from(add_bytes))
                .min(MAX_TUNNEL_CREDIT);
            match entry.outbound_credit.compare_exchange_weak(
                cur,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }
        entry.credit_notify.notify_waiters();
    }

    pub(crate) fn close_all_tunnels(&self) {
        let drained: Vec<_> = self
            .tunnels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, e)| e)
            .collect();
        for entry in drained {
            entry.close_signal();
        }
    }

    pub(crate) fn send_close_tunnel_best_effort(&self, tunnel_id: u64) {
        if let Some(removed) = self
            .tunnels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&tunnel_id)
        {
            removed.close_signal();
        }
        let senders = self
            .senders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|s| (s.data_tx.clone(), s.control_tx.clone()));
        let Some((data_tx, control_tx)) = senders else {
            return;
        };
        let frame = WireFrame::RpcRequest {
            req_id: self.next_req_id.fetch_add(1, Ordering::Relaxed),
            lane: RpcLane::Data,
            payload: HostRequest::CloseTunnel { tunnel_id },
        };
        if let Err(err) = data_tx.try_send(frame) {
            let _ = control_tx.try_send(err.into_inner());
        }
    }
}

pub(crate) fn attach_loopback_tunnel(
    inner: &Arc<MuxInner>,
    tunnel_id: u64,
) -> Result<BoxedTunnelStream, TransportError> {
    let senders = inner
        .senders
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|s| (s.control_tx.clone(), s.data_tx.clone()));
    let Some((control_tx, data_tx)) = senders else {
        inner.send_close_tunnel_best_effort(tunnel_id);
        return Err(TransportError::Closed);
    };
    let entry = Arc::clone(
        inner
            .tunnels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(tunnel_id)
            .or_insert_with(TunnelEntry::new),
    );
    let Some(mut inbound_rx) = entry
        .pending_rx
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    else {
        inner.send_close_tunnel_best_effort(tunnel_id);
        return Err(TransportError::Closed);
    };

    let (client_io, bridge_io) = tokio::io::duplex(TUNNEL_CREDIT_WINDOW as usize);
    let (mut bridge_read, mut bridge_write) = tokio::io::split(bridge_io);
    let inbound_task = tokio::spawn(async move {
        let mut unacked = 0_u32;
        while let Some(chunk) = inbound_rx.recv().await {
            if chunk.is_empty() || bridge_write.write_all(&chunk).await.is_err() {
                break;
            }
            unacked = unacked.saturating_add(u32::try_from(chunk.len()).unwrap_or(u32::MAX));
            if unacked >= CREDIT_REPLENISH_THRESHOLD {
                let credit = WireFrame::TunnelCredit {
                    tunnel_id,
                    add_bytes: unacked,
                };
                if control_tx.send(credit).await.is_err() {
                    break;
                }
                unacked = 0;
            }
        }
        let _ = bridge_write.shutdown().await;
    });

    let (credit, notify, closed) = (
        Arc::clone(&entry.outbound_credit),
        Arc::clone(&entry.credit_notify),
        Arc::clone(&entry.closed),
    );
    let outbound_task = tokio::spawn(async move {
        let (mut buf, mut stream_seq) = (vec![0_u8; WRITE_CHUNK_BYTES], 1_u64);
        loop {
            let n = match bridge_read.read(&mut buf).await {
                Ok(0) => {
                    let eof = WireFrame::TunnelData {
                        tunnel_id,
                        stream_seq,
                        chunk: Vec::new(),
                    };
                    let _ = data_tx.send(eof).await;
                    break;
                }
                Ok(n) => n,
                Err(_) => break,
            };
            let mut off = 0_usize;
            while off < n {
                let Some(take) = take_credit(&credit, &notify, &closed, n - off).await else {
                    return;
                };
                let frame = WireFrame::TunnelData {
                    tunnel_id,
                    stream_seq,
                    chunk: buf[off..off + take].to_vec(),
                };
                if data_tx.send(frame).await.is_err() {
                    return;
                }
                stream_seq = stream_seq.saturating_add(1);
                off += take;
            }
        }
    });

    Ok(Box::new(MuxTunnelStream {
        inner: Arc::clone(inner),
        tunnel_id,
        io: client_io,
        inbound_task,
        outbound_task,
    }))
}

async fn take_credit(
    credit: &AtomicU64,
    notify: &Notify,
    closed: &AtomicBool,
    wanted: usize,
) -> Option<usize> {
    loop {
        if closed.load(Ordering::Acquire) {
            return None;
        }
        let notified = notify.notified();
        let avail = credit.load(Ordering::Acquire);
        if avail == 0 {
            if closed.load(Ordering::Acquire) {
                return None;
            }
            notified.await;
            continue;
        }
        let take = (wanted as u64).min(avail);
        if credit
            .compare_exchange_weak(avail, avail - take, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            return Some(take as usize);
        }
    }
}

struct MuxTunnelStream {
    inner: Arc<MuxInner>,
    tunnel_id: u64,
    io: DuplexStream,
    inbound_task: JoinHandle<()>,
    outbound_task: JoinHandle<()>,
}

impl AsyncRead for MuxTunnelStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl AsyncWrite for MuxTunnelStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

impl Drop for MuxTunnelStream {
    fn drop(&mut self) {
        self.inbound_task.abort();
        self.outbound_task.abort();
        self.inner.send_close_tunnel_best_effort(self.tunnel_id);
    }
}
