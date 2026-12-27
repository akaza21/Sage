//! Leaf tunnel state shared between `session_wire` and `session_tunnel`.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::Notify;

pub const TUNNEL_CREDIT_WINDOW: u32 = 262_144;
pub(crate) const MAX_TUNNEL_CREDIT: u64 = (TUNNEL_CREDIT_WINDOW as u64) * 2;
const MAX_INBOUND_BUFFERED_BYTES: usize = MAX_TUNNEL_CREDIT as usize;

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
        }
        self.inbound_notify.notify_waiters();
        self.credit_notify.notify_waiters();
    }
}
