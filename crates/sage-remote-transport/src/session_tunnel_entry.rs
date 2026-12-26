//! Leaf tunnel state shared between `session_wire` and `session_tunnel`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::{Notify, mpsc};

pub const TUNNEL_CREDIT_WINDOW: u32 = 262_144;
pub(crate) const MAX_TUNNEL_CREDIT: u64 = (TUNNEL_CREDIT_WINDOW as u64) * 2;
const INBOUND_CHANNEL_CAP: usize = 256;

pub(crate) struct TunnelEntry {
    pub(crate) inbound_tx: mpsc::Sender<Vec<u8>>,
    pub(crate) pending_rx: Mutex<Option<mpsc::Receiver<Vec<u8>>>>,
    pub(crate) outbound_credit: Arc<AtomicU64>,
    pub(crate) credit_notify: Arc<Notify>,
    pub(crate) closed: Arc<AtomicBool>,
}

impl TunnelEntry {
    pub(crate) fn new() -> Arc<Self> {
        let (inbound_tx, inbound_rx) = mpsc::channel(INBOUND_CHANNEL_CAP);
        Arc::new(Self {
            inbound_tx,
            pending_rx: Mutex::new(Some(inbound_rx)),
            outbound_credit: Arc::new(AtomicU64::new(u64::from(TUNNEL_CREDIT_WINDOW))),
            credit_notify: Arc::new(Notify::new()),
            closed: Arc::new(AtomicBool::new(false)),
        })
    }

    pub(crate) fn close_signal(&self) {
        self.closed.store(true, Ordering::Release);
        self.credit_notify.notify_waiters();
    }
}
