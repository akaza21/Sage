//! Bounded 512-event replay ring buffer and 256-event / 4 MiB per-client shedding queue.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use sage_core::encoded_len::encoded_len;
use sage_core::sync::lock;
use sage_host_protocol::event::{HostEvent, MAX_STREAM_DELTA_BYTES, SequencedHostEvent};
use sage_host_runtime::local_engine::LocalHostEngine;
use tokio::sync::{Notify, watch};
use uuid::Uuid;

pub use crate::daemon_lanes::{
    CONTROL_MAX_QUEUED_BYTES, DATA_MAX_QUEUED_BYTES, REPLY_MAX_QUEUED_BYTES,
};

pub(crate) struct ClientHandle {
    pub(crate) events: Arc<Mutex<ClientEventQueue>>,
    pub(crate) event_notify: Arc<Notify>,
    /// The hash of its token when it is a paired device.
    pub(crate) device: Option<String>,
    pub(crate) supports_stream_delta: bool,
    shown_chats: Arc<Mutex<HashSet<String>>>,
}

impl ClientHandle {
    pub(crate) fn new(
        events: Arc<Mutex<ClientEventQueue>>,
        event_notify: Arc<Notify>,
        device: Option<String>,
        supports_stream_delta: bool,
    ) -> Self {
        Self {
            events,
            event_notify,
            device,
            supports_stream_delta,
            shown_chats: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub(crate) fn shows_chat(&self, chat_id: &str) -> bool {
        lock(&self.shown_chats).contains(chat_id)
    }

    pub(crate) fn set_shown_chats(&self, chat_ids: &[String]) {
        let mut shown = lock(&self.shown_chats);
        shown.clear();
        shown.extend(chat_ids.iter().cloned());
    }
}

#[derive(Default)]
pub(crate) struct AcceptGate {
    pub(crate) closed: bool,
    pub(crate) pending_handshakes: u32,
}

pub(crate) struct HandshakeGuard {
    state: Arc<DaemonState>,
}

impl Drop for HandshakeGuard {
    fn drop(&mut self) {
        let mut gate = self
            .state
            .accept_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        gate.pending_handshakes = gate.pending_handshakes.saturating_sub(1);
    }
}

pub(crate) struct DaemonState {
    pub(crate) engine: Arc<LocalHostEngine>,
    pub(crate) clients: Mutex<HashMap<String, ClientHandle>>,
    pub(crate) ring: Mutex<EventRingBuffer>,
    pub(crate) active_remote_children: AtomicU32,
    pub(crate) accept_gate: Mutex<AcceptGate>,
    pub(crate) shutdown_tx: watch::Sender<bool>,
    pub(crate) runs_in_app: bool,
    pub(crate) pairings_changed: watch::Sender<()>,
    pub(crate) address_withdrawn: watch::Sender<()>,
}

impl DaemonState {
    pub(crate) fn new(engine: Arc<LocalHostEngine>, runs_in_app: bool) -> Arc<Self> {
        let latest_seq = engine.event_seq();
        Arc::new(Self {
            engine,
            clients: Mutex::new(HashMap::new()),
            ring: Mutex::new(EventRingBuffer::starting_at(latest_seq)),
            active_remote_children: AtomicU32::new(0),
            accept_gate: Mutex::new(AcceptGate::default()),
            shutdown_tx: watch::Sender::new(false),
            runs_in_app,
            pairings_changed: watch::Sender::new(()),
            address_withdrawn: watch::Sender::new(()),
        })
    }

    pub(crate) fn device_of(&self, client_id: &str) -> Option<String> {
        lock(&self.clients).get(client_id)?.device.clone()
    }

    pub(crate) fn set_client_shown_chats(&self, client_id: &str, chat_ids: &[String]) {
        let supports_stream_delta = {
            let clients = lock(&self.clients);
            let Some(client) = clients.get(client_id) else {
                return;
            };
            client.set_shown_chats(chat_ids);
            client.supports_stream_delta
        };
        sage_acp_core::visibility::set_client_stream_delta_capable(
            client_id,
            supports_stream_delta,
        );
    }

    pub(crate) fn connected_client_count(&self) -> u32 {
        let guard = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        u32::try_from(guard.len()).unwrap_or(u32::MAX)
    }

    pub(crate) fn try_begin_handshake(self: &Arc<Self>) -> Option<HandshakeGuard> {
        let mut gate = self
            .accept_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if gate.closed {
            return None;
        }
        gate.pending_handshakes = gate.pending_handshakes.saturating_add(1);
        Some(HandshakeGuard {
            state: Arc::clone(self),
        })
    }

    pub(crate) fn has_activity(&self) -> bool {
        let pending = self
            .accept_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pending_handshakes;
        pending > 0
            || self.connected_client_count() > 0
            || self.engine.active_turn_count() > 0
            || self.engine.active_pty_count() > 0
            || self.active_remote_children.load(Ordering::Acquire) > 0
    }

    pub(crate) fn try_begin_shutdown(&self, force: bool, max_allowed_clients: u32) -> bool {
        let mut gate = self
            .accept_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if gate.closed {
            return true;
        }
        gate.closed = true;
        if !force {
            let clients = self.connected_client_count();
            let turns = self.engine.active_turn_count();
            let ptys = self.engine.active_pty_count();
            let children = self.active_remote_children.load(Ordering::Acquire);
            if gate.pending_handshakes > 0
                || clients > max_allowed_clients
                || turns > 0
                || ptys > 0
                || children > 0
            {
                gate.closed = false;
                return false;
            }
        }
        true
    }
}

pub const MAX_RING_EVENTS: usize = 512;
pub const MAX_RING_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_CLIENT_EVENTS: usize = 256;
pub const MAX_CLIENT_EVENT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default)]
pub struct EventRingBuffer {
    entries: VecDeque<(SequencedHostEvent, usize)>,
    total_bytes: usize,
    latest_seq: u64,
}

impl EventRingBuffer {
    pub fn starting_at(latest_seq: u64) -> Self {
        Self {
            latest_seq,
            ..Self::default()
        }
    }

    pub fn latest_seq(&self) -> u64 {
        self.latest_seq
    }

    pub fn push(&mut self, event: SequencedHostEvent) {
        if matches!(event.event, HostEvent::ChatStreamDelta(_)) {
            return;
        }
        let size = estimate_event_bytes(&event);
        self.latest_seq = self.latest_seq.max(event.seq);
        if size > MAX_RING_BYTES {
            self.entries.clear();
            self.total_bytes = 0;
            return;
        }
        while self.entries.len() >= MAX_RING_EVENTS
            || self.total_bytes.saturating_add(size) > MAX_RING_BYTES
        {
            let Some((_, old_size)) = self.entries.pop_front() else {
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(old_size);
        }
        self.total_bytes = self.total_bytes.saturating_add(size);
        self.entries.push_back((event, size));
    }

    pub fn replay_from(&self, last_seq: u64) -> Option<Vec<SequencedHostEvent>> {
        if last_seq > self.latest_seq {
            return None;
        }
        if last_seq == self.latest_seq {
            return Some(Vec::new());
        }
        let first_seq = self.entries.front()?.0.seq;
        if last_seq.saturating_add(1) < first_seq {
            return None;
        }
        Some(
            self.entries
                .iter()
                .filter(|(ev, _)| ev.seq > last_seq)
                .map(|(ev, _)| ev.clone())
                .collect(),
        )
    }
}

#[derive(Default)]
pub struct ClientEventQueue {
    entries: VecDeque<(SequencedHostEvent, usize)>,
    total_bytes: usize,
    needs_resync: bool,
    event_log_id: Uuid,
    last_seq: u64,
}

impl ClientEventQueue {
    pub fn new(event_log_id: Uuid) -> Self {
        Self {
            entries: VecDeque::new(),
            total_bytes: 0,
            needs_resync: false,
            event_log_id,
            last_seq: 0,
        }
    }

    pub fn push(&mut self, event: SequencedHostEvent) {
        if let HostEvent::ChatStreamDelta(ref delta) = event.event
            && (delta.delta_text.is_empty() || delta.delta_text.len() > MAX_STREAM_DELTA_BYTES)
        {
            return;
        }
        self.event_log_id = event.event_log_id;
        self.last_seq = self.last_seq.max(event.seq);

        if self.needs_resync && is_coalescable(&event.event) {
            return;
        }
        if let HostEvent::ChatStreamDelta(ref incoming) = event.event
            && let Some((back_ev, back_size)) = self.entries.back_mut()
            && let HostEvent::ChatStreamDelta(ref mut tail) = back_ev.event
            && tail.try_merge(incoming)
        {
            let new_size = estimate_event_bytes(back_ev);
            self.total_bytes = self
                .total_bytes
                .saturating_sub(*back_size)
                .saturating_add(new_size);
            *back_size = new_size;
            if self.total_bytes > MAX_CLIENT_EVENT_BYTES {
                self.shed_coalescable();
                self.needs_resync = true;
            }
            return;
        }
        let size = estimate_event_bytes(&event);
        if self.entries.len() >= MAX_CLIENT_EVENTS
            || self.total_bytes.saturating_add(size) > MAX_CLIENT_EVENT_BYTES
        {
            self.shed_coalescable();
            self.needs_resync = true;
            if is_coalescable(&event.event) {
                return;
            }
            while (self.entries.len() >= MAX_CLIENT_EVENTS
                || self.total_bytes.saturating_add(size) > MAX_CLIENT_EVENT_BYTES)
                && !self.entries.is_empty()
            {
                if let Some((_, old_size)) = self.entries.pop_front() {
                    self.total_bytes = self.total_bytes.saturating_sub(old_size);
                }
            }
        }
        if size <= MAX_CLIENT_EVENT_BYTES {
            self.total_bytes = self.total_bytes.saturating_add(size);
            self.entries.push_back((event, size));
        }
    }

    pub fn pop(&mut self) -> Option<SequencedHostEvent> {
        if let Some((ev, size)) = self.entries.pop_front() {
            self.total_bytes = self.total_bytes.saturating_sub(size);
            return Some(ev);
        }
        if self.needs_resync {
            self.needs_resync = false;
            return Some(SequencedHostEvent {
                event_log_id: self.event_log_id,
                seq: self.last_seq,
                event: HostEvent::Resync,
            });
        }
        None
    }

    fn shed_coalescable(&mut self) {
        let mut kept = VecDeque::with_capacity(self.entries.len());
        let mut kept_bytes = 0usize;
        for (ev, size) in self.entries.drain(..) {
            if !is_coalescable(&ev.event) {
                kept_bytes = kept_bytes.saturating_add(size);
                kept.push_back((ev, size));
            }
        }
        self.entries = kept;
        self.total_bytes = kept_bytes;
    }
}

fn is_coalescable(event: &HostEvent) -> bool {
    matches!(
        event,
        HostEvent::ProjectionChanged { .. }
            | HostEvent::ChatStreamDelta(_)
            | HostEvent::ArtifactsChanged { .. }
            | HostEvent::SubthreadsChanged { .. }
            | HostEvent::OpenRequestsChanged
            | HostEvent::HarnessesUpdated
            | HostEvent::HarnessModelsReady { .. }
            | HostEvent::CommandsChanged
            | HostEvent::McpServersChanged
            | HostEvent::PinnedAppsChanged
            | HostEvent::RepoStateChanged { .. }
            | HostEvent::QuotaUpdated(_)
            | HostEvent::RemotePortsChanged { .. }
            | HostEvent::ComputerLoad { .. }
            | HostEvent::Resync
    )
}

fn estimate_event_bytes(event: &SequencedHostEvent) -> usize {
    encoded_len(event).unwrap_or(256)
}
