//! Leaf tunnel state and flow-control telemetry shared across `session_wire`, `session_tunnel`,
//! and `session_terminals` (`#1418`).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;

pub const TUNNEL_CREDIT_WINDOW: u32 = 262_144;
pub(crate) const MAX_TUNNEL_CREDIT: u64 = (TUNNEL_CREDIT_WINDOW as u64) * 2;
const MAX_INBOUND_BUFFERED_BYTES: usize = MAX_TUNNEL_CREDIT as usize;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FlowControlSnapshot {
    pub starvation_events: u64,
    pub credit_starvation_ms: u64,
    pub credits_sent: u64,
    pub credit_bytes_sent: u64,
    pub discarded_duplicate_seqs: u64,
    pub queued_bytes: usize,
    pub active_streams: usize,
}

#[derive(Default)]
pub(crate) struct FlowControlCounters {
    pub(crate) starvation_events: AtomicU64,
    pub(crate) credit_starvation_us: AtomicU64,
    pub(crate) credits_sent: AtomicU64,
    pub(crate) credit_bytes_sent: AtomicU64,
    pub(crate) discarded_duplicate_seqs: AtomicU64,
}

impl FlowControlCounters {
    pub(crate) fn record_starvation(&self, wait: Duration) {
        self.starvation_events.fetch_add(1, Ordering::Relaxed);
        let us = u64::try_from(wait.as_micros()).unwrap_or(u64::MAX);
        self.credit_starvation_us.fetch_add(us, Ordering::Relaxed);
    }

    pub(crate) fn record_credit_sent(&self, bytes: u32) {
        self.credits_sent.fetch_add(1, Ordering::Relaxed);
        self.credit_bytes_sent
            .fetch_add(u64::from(bytes), Ordering::Relaxed);
    }

    pub(crate) fn record_duplicate_seq(&self) {
        self.discarded_duplicate_seqs
            .fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn snapshot(
        &self,
        queued_bytes: usize,
        active_streams: usize,
    ) -> FlowControlSnapshot {
        FlowControlSnapshot {
            starvation_events: self.starvation_events.load(Ordering::Relaxed),
            credit_starvation_ms: self.credit_starvation_us.load(Ordering::Relaxed) / 1000,
            credits_sent: self.credits_sent.load(Ordering::Relaxed),
            credit_bytes_sent: self.credit_bytes_sent.load(Ordering::Relaxed),
            discarded_duplicate_seqs: self.discarded_duplicate_seqs.load(Ordering::Relaxed),
            queued_bytes,
            active_streams,
        }
    }
}

#[derive(Default)]
struct InboundByteQueue {
    chunks: VecDeque<Vec<u8>>,
    buffered_bytes: usize,
    eof: bool,
    closed: bool,
    attached: bool,
}

pub(crate) struct TunnelEntry {
    inbound: Mutex<InboundByteQueue>,
    inbound_notify: Notify,
    pub(crate) outbound_credit: Arc<AtomicU64>,
    pub(crate) credit_notify: Arc<Notify>,
    pub(crate) closed: Arc<AtomicBool>,
}

impl TunnelEntry {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            inbound: Mutex::new(InboundByteQueue::default()),
            inbound_notify: Notify::new(),
            outbound_credit: Arc::new(AtomicU64::new(u64::from(TUNNEL_CREDIT_WINDOW))),
            credit_notify: Arc::new(Notify::new()),
            closed: Arc::new(AtomicBool::new(false)),
        })
    }

    pub(crate) fn claim_inbound(&self) -> bool {
        let mut q = self.inbound.lock().unwrap_or_else(PoisonError::into_inner);
        if q.attached || q.closed {
            return false;
        }
        q.attached = true;
        true
    }

    pub(crate) fn has_queued_inbound(&self) -> bool {
        let q = self.inbound.lock().unwrap_or_else(PoisonError::into_inner);
        !q.chunks.is_empty()
    }

    pub(crate) fn buffered_bytes(&self) -> usize {
        self.inbound
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .buffered_bytes
    }

    /// Returns `true` if the byte bound was exceeded or EOF was received (caller should remove entry).
    pub(crate) fn push_inbound(&self, chunk: Vec<u8>) -> bool {
        let mut q = self.inbound.lock().unwrap_or_else(PoisonError::into_inner);
        if q.closed || q.eof {
            return true;
        }
        if chunk.is_empty() {
            q.eof = true;
            drop(q);
            self.inbound_notify.notify_waiters();
            return true;
        }
        let next_bytes = q.buffered_bytes.saturating_add(chunk.len());
        if next_bytes > MAX_INBOUND_BUFFERED_BYTES {
            q.closed = true;
            q.chunks.clear();
            q.chunks.shrink_to_fit();
            q.buffered_bytes = 0;
            drop(q);
            self.inbound_notify.notify_waiters();
            return true;
        }
        q.buffered_bytes = next_bytes;
        q.chunks.push_back(chunk);
        drop(q);
        self.inbound_notify.notify_one();
        false
    }

    pub(crate) async fn pop_inbound(&self) -> Option<Vec<u8>> {
        loop {
            let notified = self.inbound_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut q = self.inbound.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(chunk) = q.chunks.pop_front() {
                    q.buffered_bytes = q.buffered_bytes.saturating_sub(chunk.len());
                    return Some(chunk);
                }
                if q.eof || q.closed {
                    return None;
                }
            }
            notified.await;
        }
    }

    pub(crate) fn close_signal(&self) {
        self.closed.store(true, Ordering::Release);
        {
            let mut q = self.inbound.lock().unwrap_or_else(PoisonError::into_inner);
            q.closed = true;
            q.chunks.clear();
            q.chunks.shrink_to_fit();
            q.buffered_bytes = 0;
        }
        self.inbound_notify.notify_waiters();
        self.credit_notify.notify_waiters();
    }
}
