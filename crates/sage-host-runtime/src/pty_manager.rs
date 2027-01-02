//! Credit-bounded remote PTY session registry, replay ring buffer, flow telemetry,
//! per-handle write/resize coordination, and orphan reaping (`#1417`, `#1418`, `#1438`).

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

/// Per-PTY flow-control telemetry counters (`#1418`).
#[derive(Default)]
pub(crate) struct PtyFlowStats {
    pub(crate) starvation_events: AtomicU64,
    pub(crate) credit_starvation_ms: AtomicU64,
    pub(crate) bytes_sent: AtomicU64,
}

impl PtyFlowStats {
    pub(crate) fn record_starvation(&self, elapsed: Duration) {
        let ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
        self.credit_starvation_ms.fetch_add(ms, Ordering::Relaxed);
    }

    pub(crate) fn snapshot(
        &self,
        discarded_replay_bytes: u64,
        queued_replay_bytes: usize,
    ) -> PtyFlowSnapshot {
        PtyFlowSnapshot {
            starvation_events: self.starvation_events.load(Ordering::Relaxed),
            credit_starvation_ms: self.credit_starvation_ms.load(Ordering::Relaxed),
            bytes_sent: self.bytes_sent.load(Ordering::Relaxed),
            discarded_replay_bytes,
            queued_replay_bytes,
        }
    }
}

/// Read-only snapshot of remote PTY flow-control and replay stats (`#1418`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PtyFlowSnapshot {
    pub starvation_events: u64,
    pub credit_starvation_ms: u64,
    pub bytes_sent: u64,
    pub discarded_replay_bytes: u64,
    pub queued_replay_bytes: usize,
}

#[derive(Default)]
pub(crate) struct PtyReplayRing {
    chunks: VecDeque<(u64, Vec<u8>)>,
    total_bytes: usize,
    discarded_bytes: u64,
    latest_seq: u64,
}

impl PtyReplayRing {
    pub(crate) fn push(&mut self, stream_seq: u64, chunk: Vec<u8>) {
        self.latest_seq = self.latest_seq.max(stream_seq);
        let len = chunk.len();
        if len > MAX_PTY_REPLAY_BYTES {
            self.discarded_bytes = self
                .discarded_bytes
                .saturating_add(self.total_bytes as u64)
                .saturating_add((len - MAX_PTY_REPLAY_BYTES) as u64);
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
            self.discarded_bytes = self.discarded_bytes.saturating_add(old.len() as u64);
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

    /// Walks backwards from the newest chunks to copy at most `MAX_LAG_SNAPSHOT_BYTES`
    /// directly without first duplicating the full 256 KiB replay ring (`#1418`).
    pub(crate) fn latest_snapshot(&self) -> Option<(u64, Vec<u8>)> {
        if self.chunks.is_empty() {
            return None;
        }
        let target = self.total_bytes.min(MAX_LAG_SNAPSHOT_BYTES);
        let mut remaining = target;
        let mut start_idx = self.chunks.len();
        let mut first_slice_offset = 0usize;
        for (idx, (_, chunk)) in self.chunks.iter().enumerate().rev() {
            start_idx = idx;
            if chunk.len() >= remaining {
                first_slice_offset = chunk.len() - remaining;
                break;
            }
            remaining -= chunk.len();
        }
        let mut combined = Vec::with_capacity(target);
        for (offset_idx, (_, chunk)) in self.chunks.iter().skip(start_idx).enumerate() {
            let slice = if offset_idx == 0 {
                &chunk[first_slice_offset..]
            } else {
                chunk.as_slice()
            };
            combined.extend_from_slice(slice);
        }
        Some((self.latest_seq, combined))
    }

    pub(crate) fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub(crate) fn discarded_bytes(&self) -> u64 {
        self.discarded_bytes
    }

    pub(crate) fn clear_and_shrink(&mut self) {
        self.chunks.clear();
        self.chunks.shrink_to_fit();
        self.total_bytes = 0;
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
    pub(crate) write_lock: Arc<tokio::sync::Mutex<()>>,
    pub(crate) last_write_seq: Arc<AtomicU64>,
    pub(crate) resize_lock: Arc<tokio::sync::Mutex<()>>,
    pub(crate) pending_resize: Arc<Mutex<Option<(u16, u16)>>>,
    pub(crate) flow_stats: Arc<PtyFlowStats>,
}

impl RemotePtyEntry {
    pub(crate) fn close_and_release_buffers(&self) {
        self.closed.store(true, Ordering::Release);
        self.credit_notify.notify_waiters();
        self.replay
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear_and_shrink();
    }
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
                entry.close_and_release_buffers();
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

    pub(crate) fn total_replay_bytes(&self) -> usize {
        let guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        guard
            .values()
            .map(|entry| {
                entry
                    .replay
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .total_bytes()
            })
            .sum()
    }

    pub(crate) fn flow_stats(&self, handle: u64) -> Option<PtyFlowSnapshot> {
        let guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = guard.get(&handle)?;
        let replay = entry.replay.lock().unwrap_or_else(PoisonError::into_inner);
        Some(
            entry
                .flow_stats
                .snapshot(replay.discarded_bytes(), replay.total_bytes()),
        )
    }

    pub(crate) fn clear_all(&self) {
        let mut guard = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        for (_, entry) in guard.drain() {
            entry.close_and_release_buffers();
        }
    }
}
