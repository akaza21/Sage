//! RAII byte-bounded async MPSC channels (`#1411`).
//!
//! Each channel enforces both a message-count ceiling and a byte-budget ceiling using
//! `1 KiB` semaphore permits owned by every queued item. Dropping an item on write
//! completion, error, cancellation, abort, or disconnect releases its permits automatically.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};

/// Granularity of byte semaphore permits (`1 KiB`).
pub const BYTE_PERMIT_UNIT: usize = 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum TrySendError<T> {
    Full(T),
    Closed(T),
}

/// RAII byte accounting guard held until a queued item finishes writing or is dropped.
pub struct BytePermitGuard {
    bytes: usize,
    live_bytes: Arc<AtomicUsize>,
    _permit: OwnedSemaphorePermit,
}

impl Drop for BytePermitGuard {
    fn drop(&mut self) {
        self.live_bytes.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

/// A queued item together with its enqueue timestamp and RAII byte permit guard.
pub struct QueuedItem<T> {
    value: T,
    enqueued_at: Instant,
    guard: BytePermitGuard,
}

impl<T> QueuedItem<T> {
    pub fn value(&self) -> &T {
        &self.value
    }

    pub fn bytes(&self) -> usize {
        self.guard.bytes
    }

    pub fn enqueued_at(&self) -> Instant {
        self.enqueued_at
    }

    /// Splits the queued value from its RAII permit guard so callers can move `T`
    /// zero-copy into a writer while holding the byte budget until the write completes.
    pub fn into_value_and_guard(self) -> (T, BytePermitGuard) {
        (self.value, self.guard)
    }
}

/// Reserved count slot + byte permits ready to commit synchronously without awaiting.
pub struct ByteBoundedPermit<T> {
    slot: mpsc::OwnedPermit<QueuedItem<T>>,
    permit: OwnedSemaphorePermit,
    bytes: usize,
    live_bytes: Arc<AtomicUsize>,
    peak_bytes: Arc<AtomicUsize>,
}

impl<T> ByteBoundedPermit<T> {
    pub fn send(self, value: T) {
        let now_live = self.live_bytes.fetch_add(self.bytes, Ordering::AcqRel) + self.bytes;
        self.peak_bytes.fetch_max(now_live, Ordering::AcqRel);
        let item = QueuedItem {
            value,
            enqueued_at: Instant::now(),
            guard: BytePermitGuard {
                bytes: self.bytes,
                live_bytes: self.live_bytes,
                _permit: self.permit,
            },
        };
        let _ = self.slot.send(item);
    }
}

pub struct ByteBoundedSender<T> {
    tx: mpsc::Sender<QueuedItem<T>>,
    sem: Arc<Semaphore>,
    max_bytes: usize,
    max_permits: usize,
    live_bytes: Arc<AtomicUsize>,
    peak_bytes: Arc<AtomicUsize>,
}

impl<T> Clone for ByteBoundedSender<T> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            sem: Arc::clone(&self.sem),
            max_bytes: self.max_bytes,
            max_permits: self.max_permits,
            live_bytes: Arc::clone(&self.live_bytes),
            peak_bytes: Arc::clone(&self.peak_bytes),
        }
    }
}

impl<T> ByteBoundedSender<T> {
    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    pub fn max_permits(&self) -> usize {
        self.max_permits
    }

    pub fn available_permits(&self) -> usize {
        self.sem.available_permits()
    }

    pub fn queued_bytes(&self) -> usize {
        self.live_bytes.load(Ordering::Acquire)
    }

    pub fn peak_queued_bytes(&self) -> usize {
        self.peak_bytes.load(Ordering::Acquire)
    }

    pub async fn closed(&self) {
        self.tx.closed().await;
    }

    fn permits_for(&self, bytes: usize) -> u32 {
        let units = bytes.div_ceil(BYTE_PERMIT_UNIT).max(1);
        let clamped = units.min(self.max_permits);
        u32::try_from(clamped).unwrap_or(u32::MAX)
    }

    pub async fn reserve(&self, bytes: usize) -> Result<ByteBoundedPermit<T>, ()> {
        let needed = self.permits_for(bytes);
        let permit = tokio::select! {
            biased;
            () = self.tx.closed() => return Err(()),
            acquired = Arc::clone(&self.sem).acquire_many_owned(needed) => {
                acquired.map_err(|_| ())?
            }
        };
        let slot = self.tx.clone().reserve_owned().await.map_err(|_| ())?;
        Ok(ByteBoundedPermit {
            slot,
            permit,
            bytes,
            live_bytes: Arc::clone(&self.live_bytes),
            peak_bytes: Arc::clone(&self.peak_bytes),
        })
    }

    pub async fn send(&self, value: T, bytes: usize) -> Result<(), T> {
        match self.reserve(bytes).await {
            Ok(permit) => {
                permit.send(value);
                Ok(())
            }
            Err(()) => Err(value),
        }
    }

    pub fn try_send(&self, value: T, bytes: usize) -> Result<(), TrySendError<T>> {
        if self.tx.is_closed() {
            return Err(TrySendError::Closed(value));
        }
        let needed = self.permits_for(bytes);
        let Ok(permit) = Arc::clone(&self.sem).try_acquire_many_owned(needed) else {
            return Err(TrySendError::Full(value));
        };
        let slot = match self.tx.try_reserve() {
            Ok(slot) => slot,
            Err(mpsc::error::TrySendError::Full(())) => return Err(TrySendError::Full(value)),
            Err(mpsc::error::TrySendError::Closed(())) => return Err(TrySendError::Closed(value)),
        };
        let now_live = self.live_bytes.fetch_add(bytes, Ordering::AcqRel) + bytes;
        self.peak_bytes.fetch_max(now_live, Ordering::AcqRel);
        slot.send(QueuedItem {
            value,
            enqueued_at: Instant::now(),
            guard: BytePermitGuard {
                bytes,
                live_bytes: Arc::clone(&self.live_bytes),
                _permit: permit,
            },
        });
        Ok(())
    }
}

pub struct ByteBoundedReceiver<T> {
    rx: mpsc::Receiver<QueuedItem<T>>,
    live_bytes: Arc<AtomicUsize>,
    peak_bytes: Arc<AtomicUsize>,
    max_bytes: usize,
}

impl<T> ByteBoundedReceiver<T> {
    pub async fn recv(&mut self) -> Option<QueuedItem<T>> {
        self.rx.recv().await
    }

    pub fn try_recv(&mut self) -> Result<QueuedItem<T>, mpsc::error::TryRecvError> {
        self.rx.try_recv()
    }

    pub fn close(&mut self) {
        self.rx.close();
    }

    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    pub fn queued_bytes(&self) -> usize {
        self.live_bytes.load(Ordering::Acquire)
    }

    pub fn peak_queued_bytes(&self) -> usize {
        self.peak_bytes.load(Ordering::Acquire)
    }
}

pub fn byte_bounded_channel<T>(
    count_cap: usize,
    max_bytes: usize,
) -> (ByteBoundedSender<T>, ByteBoundedReceiver<T>) {
    let count_cap = count_cap.max(1);
    let max_permits = max_bytes.div_ceil(BYTE_PERMIT_UNIT).max(1);
    let (tx, rx) = mpsc::channel(count_cap);
    let sem = Arc::new(Semaphore::new(max_permits));
    let live_bytes = Arc::new(AtomicUsize::new(0));
    let peak_bytes = Arc::new(AtomicUsize::new(0));
    (
        ByteBoundedSender {
            tx,
            sem,
            max_bytes,
            max_permits,
            live_bytes: Arc::clone(&live_bytes),
            peak_bytes: Arc::clone(&peak_bytes),
        },
        ByteBoundedReceiver {
            rx,
            live_bytes,
            peak_bytes,
            max_bytes,
        },
    )
}
