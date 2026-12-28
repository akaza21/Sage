//! Credit-bounded remote PTY session registry, replay ring buffer, and orphan reaping.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use sage_host_protocol::rpc::HostRpcError;
use sage_terminal::{TerminalAuthority, TerminalHandle, TerminalScope};
use tokio::sync::{Notify, broadcast};

use crate::engine_state_types::{MAX_CREDIT_BYTES, TerminalStreamEvent};

pub(crate) const MAX_PTY_REPLAY_BYTES: usize = 256 * 1024;
const MAX_LAG_SNAPSHOT_BYTES: usize = 64 * 1024;

#[derive(Default)]
pub(crate) struct PtyReplayRing {
    chunks: VecDeque<(u64, Vec<u8>)>,
    total_bytes: usize,
    latest_seq: u64,
}

impl PtyReplayRing {
    pub(crate) fn push(&mut self, stream_seq: u64, chunk: Vec<u8>) {
        self.latest_seq = self.latest_seq.max(stream_seq);
        let len = chunk.len();
        if len > MAX_PTY_REPLAY_BYTES {
            self.chunks.clear();
            self.total_bytes = 0;
            let tail = chunk[len - MAX_PTY_REPLAY_BYTES..].to_vec();
            self.total_bytes = tail.len();
            self.chunks.push_back((stream_seq, tail));
            return;
        }
        while self.total_bytes.saturating_add(len) > MAX_PTY_REPLAY_BYTES {
            let Some((_, old)) = self.chunks.pop_front() else {
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(old.len());
        }
        self.total_bytes = self.total_bytes.saturating_add(len);
        self.chunks.push_back((stream_seq, chunk));
    }

    pub(crate) fn replay_since(&self, last_stream_seq: u64) -> (Vec<(u64, Vec<u8>)>, u64, bool) {
        if last_stream_seq >= self.latest_seq {
            return (Vec::new(), self.latest_seq, false);
        }
        let first_seq = self.chunks.front().map_or(self.latest_seq + 1, |(s, _)| *s);
        let gap = last_stream_seq.saturating_add(1) < first_seq;
        let out = self
            .chunks
            .iter()
            .filter(|(seq, _)| *seq > last_stream_seq)
            .cloned()
            .collect();
        (out, self.latest_seq, gap)
    }

    pub(crate) fn latest_snapshot(&self) -> Option<(u64, Vec<u8>)> {
        if self.chunks.is_empty() {
            return None;
        }
        let mut combined = Vec::with_capacity(self.total_bytes.min(MAX_LAG_SNAPSHOT_BYTES));
        for (_, chunk) in &self.chunks {
            combined.extend_from_slice(chunk);
        }
        if combined.len() > MAX_LAG_SNAPSHOT_BYTES {
            combined = combined.split_off(combined.len() - MAX_LAG_SNAPSHOT_BYTES);
        }
        Some((self.latest_seq, combined))
    }
}

pub struct PtyAttachmentGuard {
    attached_clients: Arc<AtomicUsize>,
    detached_since: Arc<Mutex<Option<Instant>>>,
}

impl PtyAttachmentGuard {
    pub(crate) fn acquire(
        attached_clients: Arc<AtomicUsize>,
        detached_since: Arc<Mutex<Option<Instant>>>,
    ) -> Self {
        attached_clients.fetch_add(1, Ordering::AcqRel);
        *detached_since
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        Self {
            attached_clients,
            detached_since,
        }
    }
}

impl Drop for PtyAttachmentGuard {
    fn drop(&mut self) {
        if self.attached_clients.fetch_sub(1, Ordering::AcqRel) == 1 {
            *self
                .detached_since
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        }
    }
}

pub(crate) struct RemotePtyEntry {
    /// The paired device that opened it, when one did.
    pub(crate) device: Option<String>,
    pub(crate) scope: TerminalScope,
    pub(crate) handle: TerminalHandle,
    pub(crate) folder: Option<PathBuf>,
    pub(crate) authority: Arc<dyn TerminalAuthority + Send + Sync>,
    pub(crate) credit: Arc<AtomicU64>,
    pub(crate) credit_notify: Arc<Notify>,
    pub(crate) closed: Arc<AtomicBool>,
    pub(crate) stream_tx: broadcast::Sender<TerminalStreamEvent>,
    pub(crate) initial_rx: Mutex<Option<broadcast::Receiver<TerminalStreamEvent>>>,
    pub(crate) replay: Arc<Mutex<PtyReplayRing>>,
    pub(crate) attached_clients: Arc<AtomicUsize>,
    pub(crate) detached_since: Arc<Mutex<Option<Instant>>>,
}

pub(crate) struct AttachedTerminalStream {
    pub(crate) missed: Vec<(u64, Vec<u8>)>,
    pub(crate) latest_seq: u64,
    pub(crate) gap: bool,
    pub(crate) rx: broadcast::Receiver<TerminalStreamEvent>,
    pub(crate) guard: PtyAttachmentGuard,
}

#[derive(Default)]
pub(crate) struct TerminalStreamManager {
    pub(crate) sessions: Mutex<HashMap<u64, RemotePtyEntry>>,
}

impl TerminalStreamManager {
    pub(crate) fn mint_handle(&self) -> u64 {
        let guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let bytes = uuid::Uuid::new_v4().into_bytes();
            let candidate = u64::from_le_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ]);
            if candidate != 0 && !guard.contains_key(&candidate) {
                return candidate;
            }
        }
    }

    pub(crate) fn subscribe(
        &self,
        handle: u64,
    ) -> Option<broadcast::Receiver<TerminalStreamEvent>> {
        let guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = guard.get(&handle)?;
        let initial = entry
            .initial_rx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        Some(initial.unwrap_or_else(|| entry.stream_tx.subscribe()))
    }

    pub(crate) fn attach(
        &self,
        handle: u64,
        last_stream_seq: u64,
    ) -> Result<AttachedTerminalStream, HostRpcError> {
        let guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = guard.get(&handle).ok_or_else(|| HostRpcError::NotFound {
            message: format!("unknown terminal handle {handle}"),
        })?;
        let rx = entry.stream_tx.subscribe();
        let (missed, latest_seq, gap) = entry
            .replay
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replay_since(last_stream_seq);
        let attach_guard = PtyAttachmentGuard::acquire(
            Arc::clone(&entry.attached_clients),
            Arc::clone(&entry.detached_since),
        );
        Ok(AttachedTerminalStream {
            missed,
            latest_seq,
            gap,
            rx,
            guard: attach_guard,
        })
    }

    pub(crate) fn snapshot_tail(&self, handle: u64) -> Option<(u64, Vec<u8>)> {
        let guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = guard.get(&handle)?;
        let replay = Arc::clone(&entry.replay);
        drop(guard);
        replay
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .latest_snapshot()
    }

    pub(crate) fn take_orphaned(
        &self,
        idle_grace: Duration,
    ) -> Vec<(u64, TerminalScope, TerminalHandle)> {
        let now = Instant::now();
        let mut guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let expired: Vec<u64> = guard
            .iter()
            .filter_map(|(&id, entry)| {
                let detached = entry.attached_clients.load(Ordering::Acquire) == 0;
                let since = *entry
                    .detached_since
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                (detached && since.is_some_and(|t| now.duration_since(t) >= idle_grace))
                    .then_some(id)
            })
            .collect();
        let mut out = Vec::with_capacity(expired.len());
        for id in expired {
            if let Some(entry) = guard.remove(&id) {
                entry.closed.store(true, Ordering::Release);
                entry.credit_notify.notify_waiters();
                out.push((id, entry.scope, entry.handle));
            }
        }
        out
    }

    pub(crate) fn add_credit(&self, handle: u64, add_bytes: u32) -> Result<(), HostRpcError> {
        let guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = guard.get(&handle).ok_or_else(|| HostRpcError::NotFound {
            message: format!("unknown terminal handle {handle}"),
        })?;
        let mut cur = entry.credit.load(Ordering::Acquire);
        loop {
            let next = cur
                .saturating_add(u64::from(add_bytes))
                .min(MAX_CREDIT_BYTES);
            match entry
                .credit
                .compare_exchange(cur, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }
        entry.credit_notify.notify_one();
        Ok(())
    }

    pub(crate) fn open_folders(&self) -> Vec<PathBuf> {
        let guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let open = guard
            .values()
            .filter(|entry| !entry.closed.load(Ordering::Acquire));
        open.filter_map(|entry| entry.folder.clone()).collect()
    }

    pub(crate) fn active_count(&self) -> u32 {
        let guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        u32::try_from(guard.len()).unwrap_or(u32::MAX)
    }

    pub(crate) fn clear_all(&self) {
        let mut guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        for (_, entry) in guard.drain() {
            entry.closed.store(true, Ordering::Release);
            entry.credit_notify.notify_waiters();
        }
    }
}
