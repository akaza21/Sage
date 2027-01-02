//! Client-side single-flight coalescing and byte-capped LRU `KeptAnswers` (`#1409`).

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use sage_host_protocol::rpc::{
    ChangedRead, HostResponse, HostRpcError, MAX_KEPT_READS, RepeatedReadKey,
};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;

pub const DEFAULT_KEPT_ANSWERS_MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_PINNED_BASES: usize = 64;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeptAnswersStats {
    pub entries: usize,
    pub total_bytes: usize,
    pub max_bytes: usize,
    pub empty_patch_hits: u64,
    pub full_decodes: u64,
    pub evictions: u64,
    pub coalesced_waiters: u64,
}

struct CachedAnswer {
    version: u64,
    json: Arc<Value>,
    decoded: Arc<HostResponse>,
    byte_size: usize,
}

type PinnedBase = (RepeatedReadKey, u64, Arc<Value>, Arc<HostResponse>);

struct KeptInner {
    entries: VecDeque<(RepeatedReadKey, CachedAnswer)>,
    pinned_bases: VecDeque<PinnedBase>,
    total_bytes: usize,
    max_entries: usize,
    max_bytes: usize,
    empty_patch_hits: u64,
    full_decodes: u64,
    evictions: u64,
}

pub(crate) struct KeptAnswers {
    inner: Mutex<KeptInner>,
    coalesced_waiters: AtomicU64,
}

impl Default for KeptAnswers {
    fn default() -> Self {
        Self::with_caps(MAX_KEPT_READS, DEFAULT_KEPT_ANSWERS_MAX_BYTES)
    }
}

impl KeptAnswers {
    pub(crate) fn with_caps(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            inner: Mutex::new(KeptInner {
                entries: VecDeque::new(),
                pinned_bases: VecDeque::new(),
                total_bytes: 0,
                max_entries: max_entries.max(1),
                max_bytes,
                empty_patch_hits: 0,
                full_decodes: 0,
                evictions: 0,
            }),
            coalesced_waiters: AtomicU64::new(0),
        }
    }

    pub(crate) fn current_version(&self, key: &RepeatedReadKey) -> Option<u64> {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let snap = guard
            .entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, e)| (e.version, Arc::clone(&e.json), Arc::clone(&e.decoded)))?;
        guard.pinned_bases.retain(|(k, _, _, _)| k != key);
        if guard.pinned_bases.len() >= MAX_PINNED_BASES {
            guard.pinned_bases.pop_front();
        }
        guard
            .pinned_bases
            .push_back((key.clone(), snap.0, snap.1, snap.2));
        Some(snap.0)
    }

    pub(crate) fn apply_changed_read(
        &self,
        key: &RepeatedReadKey,
        expected_since: Option<u64>,
        read: ChangedRead,
    ) -> Result<Arc<HostResponse>, HostRpcError> {
        let unreadable = |message: String| HostRpcError::InvalidRequest { message };
        let pinned = {
            let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            let popped = guard
                .pinned_bases
                .iter()
                .position(|(k, _, _, _)| k == key)
                .and_then(|pos| guard.pinned_bases.remove(pos));
            if read.changes.is_empty() {
                if let Some(pos) = guard.entries.iter().position(|(k, _)| k == key) {
                    let v = guard.entries[pos].1.version;
                    if v == read.version || expected_since == Some(v) {
                        let mut entry = guard.entries.remove(pos).expect("position in bounds");
                        entry.1.version = read.version;
                        let decoded = Arc::clone(&entry.1.decoded);
                        guard.entries.push_back(entry);
                        guard.empty_patch_hits = guard.empty_patch_hits.saturating_add(1);
                        return Ok(decoded);
                    }
                }
                if let Some((_, pin_v, _, pin_dec)) = &popped
                    && (*pin_v == read.version || expected_since == Some(*pin_v))
                {
                    guard.empty_patch_hits = guard.empty_patch_hits.saturating_add(1);
                    return Ok(Arc::clone(pin_dec));
                }
            }
            popped
        };

        let mut base = {
            let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            let from_cache = guard
                .entries
                .iter()
                .find(|(k, e)| k == key && expected_since.is_none_or(|s| s == e.version))
                .map(|(_, e)| Arc::clone(&e.json));
            drop(guard);
            let arc = from_cache.or_else(|| {
                pinned
                    .filter(|(_, pin_v, _, _)| expected_since == Some(*pin_v))
                    .map(|(_, _, json, _)| json)
            });
            match arc {
                Some(a) => Arc::try_unwrap(a).unwrap_or_else(|shared| (*shared).clone()),
                None => Value::Null,
            }
        };

        read.changes
            .apply(&mut base)
            .map_err(|err| unreadable(err.to_string()))?;
        let response =
            Arc::new(HostResponse::deserialize(&base).map_err(|e| unreadable(e.to_string()))?);
        let byte_size = estimate_json_bytes(&base);
        let base_arc = Arc::new(base);

        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.full_decodes = guard.full_decodes.saturating_add(1);
        if let Some(pos) = guard.entries.iter().position(|(k, _)| k == key) {
            let old = guard.entries.remove(pos).expect("position in bounds");
            guard.total_bytes = guard.total_bytes.saturating_sub(old.1.byte_size);
        }

        if byte_size <= guard.max_bytes {
            guard.entries.push_back((
                key.clone(),
                CachedAnswer {
                    version: read.version,
                    json: base_arc,
                    decoded: Arc::clone(&response),
                    byte_size,
                },
            ));
            guard.total_bytes = guard.total_bytes.saturating_add(byte_size);
            while guard.entries.len() > guard.max_entries || guard.total_bytes > guard.max_bytes {
                let Some((_, evicted)) = guard.entries.pop_front() else {
                    break;
                };
                guard.total_bytes = guard.total_bytes.saturating_sub(evicted.byte_size);
                guard.evictions = guard.evictions.saturating_add(1);
            }
        } else {
            guard.evictions = guard.evictions.saturating_add(1);
        }
        Ok(response)
    }

    pub(crate) fn clear(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.entries.clear();
        guard.pinned_bases.clear();
        guard.total_bytes = 0;
    }

    pub(crate) fn note_coalesced_waiter(&self) {
        self.coalesced_waiters.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn stats(&self) -> KeptAnswersStats {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        KeptAnswersStats {
            entries: guard.entries.len(),
            total_bytes: guard.total_bytes,
            max_bytes: guard.max_bytes,
            empty_patch_hits: guard.empty_patch_hits,
            full_decodes: guard.full_decodes,
            evictions: guard.evictions,
            coalesced_waiters: self.coalesced_waiters.load(Ordering::Relaxed),
        }
    }
}

pub(crate) fn estimate_json_bytes(value: &Value) -> usize {
    match value {
        Value::Null => 4,
        Value::Bool(_) => 5,
        Value::Number(_) => 16,
        Value::String(s) => s.len().saturating_add(24),
        Value::Array(items) => 24_usize.saturating_add(items.iter().map(estimate_json_bytes).sum()),
        Value::Object(map) => 32_usize.saturating_add(
            map.iter()
                .map(|(k, v)| {
                    k.len()
                        .saturating_add(24)
                        .saturating_add(estimate_json_bytes(v))
                })
                .sum(),
        ),
    }
}

pub(crate) type FlightOutcome = Result<Arc<HostResponse>, HostRpcError>;
type FlightWatchRx = watch::Receiver<Option<FlightOutcome>>;

struct ActiveFlight {
    flight_id: u64,
    dispatch_gen: u64,
    conn_gen: u64,
    waiters: Arc<AtomicUsize>,
    sent: Arc<AtomicBool>,
    rx: FlightWatchRx,
    cancel_tx: Arc<Mutex<Option<oneshot::Sender<()>>>>,
}

#[derive(Default)]
pub(crate) struct InFlightReads {
    next_flight_id: AtomicU64,
    flights: Arc<Mutex<HashMap<RepeatedReadKey, ActiveFlight>>>,
}

pub(crate) enum FlightPlan {
    Joined(ReadFlightWaiter),
    AwaitStale(FlightWatchRx),
    Lead(ReadFlightLeader, ReadFlightWaiter),
}

pub(crate) struct ReadFlightLeader {
    flights: Arc<Mutex<HashMap<RepeatedReadKey, ActiveFlight>>>,
    key: RepeatedReadKey,
    flight_id: u64,
    tx: watch::Sender<Option<FlightOutcome>>,
    pub(crate) sent: Arc<AtomicBool>,
    pub(crate) cancel_rx: oneshot::Receiver<()>,
    completed: bool,
}

fn remove_matching_flight(
    flights: &Mutex<HashMap<RepeatedReadKey, ActiveFlight>>,
    key: &RepeatedReadKey,
    flight_id: u64,
) {
    let mut map = flights.lock().unwrap_or_else(PoisonError::into_inner);
    if map.get(key).is_some_and(|f| f.flight_id == flight_id) {
        map.remove(key);
    }
}

impl ReadFlightLeader {
    pub(crate) fn finish(mut self, outcome: FlightOutcome) {
        self.completed = true;
        remove_matching_flight(&self.flights, &self.key, self.flight_id);
        let _ = self.tx.send(Some(outcome));
    }
}

impl Drop for ReadFlightLeader {
    fn drop(&mut self) {
        if !self.completed {
            remove_matching_flight(&self.flights, &self.key, self.flight_id);
            let _ = self.tx.send(Some(Err(HostRpcError::Disconnected {
                message: "in-flight read cancelled".into(),
            })));
        }
    }
}

pub(crate) struct ReadFlightWaiter {
    flights: Arc<Mutex<HashMap<RepeatedReadKey, ActiveFlight>>>,
    key: RepeatedReadKey,
    flight_id: u64,
    waiters: Arc<AtomicUsize>,
    sent: Arc<AtomicBool>,
    rx: FlightWatchRx,
    cancel_tx: Arc<Mutex<Option<oneshot::Sender<()>>>>,
}

impl ReadFlightWaiter {
    pub(crate) async fn wait_until(
        mut self,
        deadline_at: Instant,
    ) -> Result<HostResponse, HostRpcError> {
        let wait_fut = async {
            loop {
                if let Some(outcome) = self.rx.borrow().clone() {
                    return outcome.map(|arc| (*arc).clone());
                }
                if self.rx.changed().await.is_err() {
                    return Err(HostRpcError::Disconnected {
                        message: "shared read channel closed".into(),
                    });
                }
            }
        };
        match tokio::time::timeout_at(deadline_at, wait_fut).await {
            Ok(res) => res,
            Err(_) if !self.sent.load(Ordering::Acquire) => Err(HostRpcError::unsent_timeout()),
            Err(_) => Err(HostRpcError::Timeout {
                message: "shared remote read timed out".into(),
            }),
        }
    }
}

impl Drop for ReadFlightWaiter {
    fn drop(&mut self) {
        if self.waiters.fetch_sub(1, Ordering::AcqRel) == 1 {
            remove_matching_flight(&self.flights, &self.key, self.flight_id);
            if let Some(tx) = self
                .cancel_tx
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
            {
                let _ = tx.send(());
            }
        }
    }
}

impl InFlightReads {
    pub(crate) fn join_or_lead(
        &self,
        key: RepeatedReadKey,
        view_gen: u64,
        conn_gen: u64,
    ) -> FlightPlan {
        let mut map = self.flights.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = map.get(&key) {
            if existing.dispatch_gen == view_gen && existing.conn_gen == conn_gen {
                existing.waiters.fetch_add(1, Ordering::AcqRel);
                let waiter = ReadFlightWaiter {
                    flights: Arc::clone(&self.flights),
                    key,
                    flight_id: existing.flight_id,
                    waiters: Arc::clone(&existing.waiters),
                    sent: Arc::clone(&existing.sent),
                    rx: existing.rx.clone(),
                    cancel_tx: Arc::clone(&existing.cancel_tx),
                };
                return FlightPlan::Joined(waiter);
            }
            return FlightPlan::AwaitStale(existing.rx.clone());
        }

        let flight_id = self.next_flight_id.fetch_add(1, Ordering::Relaxed) + 1;
        let waiters = Arc::new(AtomicUsize::new(1));
        let sent = Arc::new(AtomicBool::new(false));
        let (tx, rx) = watch::channel(None);
        let (cancel_sender, cancel_rx) = oneshot::channel();
        let cancel_tx = Arc::new(Mutex::new(Some(cancel_sender)));
        map.insert(
            key.clone(),
            ActiveFlight {
                flight_id,
                dispatch_gen: view_gen,
                conn_gen,
                waiters: Arc::clone(&waiters),
                sent: Arc::clone(&sent),
                rx: rx.clone(),
                cancel_tx: Arc::clone(&cancel_tx),
            },
        );
        let leader = ReadFlightLeader {
            flights: Arc::clone(&self.flights),
            key: key.clone(),
            flight_id,
            tx,
            sent: Arc::clone(&sent),
            cancel_rx,
            completed: false,
        };
        let waiter = ReadFlightWaiter {
            flights: Arc::clone(&self.flights),
            key,
            flight_id,
            waiters,
            sent,
            rx,
            cancel_tx,
        };
        FlightPlan::Lead(leader, waiter)
    }

    pub(crate) fn cancel_all(&self) {
        let removed: Vec<ActiveFlight> = {
            let mut map = self.flights.lock().unwrap_or_else(PoisonError::into_inner);
            map.drain().map(|(_, f)| f).collect()
        };
        for flight in removed {
            if let Some(tx) = flight
                .cancel_tx
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
            {
                let _ = tx.send(());
            }
        }
    }
}
