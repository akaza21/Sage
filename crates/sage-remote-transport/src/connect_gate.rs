//! Single-flight remote host connection deduplication and phase timing telemetry (`#1413`).

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use sage_host_protocol::route::{HostConnectError, RouteKind};
use serde::{Deserialize, Serialize};
use tokio::sync::{oneshot, watch};

/// Deterministic deduplication key isolating connection attempts by host identity,
/// route policy, and credential scope (`#1413`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConnectDedupeKey {
    pub host_key: String,
    pub route_fingerprint: u64,
    pub credential_fingerprint: u64,
}

impl ConnectDedupeKey {
    pub fn for_host(
        host_key: impl Into<String>,
        routes: &[RouteKind],
        credential_hint: &str,
    ) -> Self {
        Self {
            host_key: host_key.into(),
            route_fingerprint: fingerprint_routes(routes),
            credential_fingerprint: fnv1a_64(credential_hint.as_bytes()),
        }
    }
}

pub fn fingerprint_routes(routes: &[RouteKind]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for route in routes {
        hash = fnv1a_step(hash, route.kind_name().as_bytes());
        match route {
            RouteKind::TailscaleServeWss { url } => {
                hash = fnv1a_step(hash, url.as_bytes());
            }
            RouteKind::TailscaleSsh { target } | RouteKind::DirectSsh { target } => {
                if let Some(u) = &target.user {
                    hash = fnv1a_step(hash, u.as_bytes());
                }
                hash = fnv1a_step(hash, target.host.as_bytes());
                if let Some(p) = target.port {
                    hash = fnv1a_step(hash, &p.to_be_bytes());
                }
                if let Some(id) = &target.identity_file {
                    hash = fnv1a_step(hash, id.as_bytes());
                }
                if let Some(jump) = &target.proxy_jump {
                    hash = fnv1a_step(hash, jump.as_bytes());
                }
            }
        }
        hash = fnv1a_step(hash, &[0xff]);
    }
    hash
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    fnv1a_step(0xcbf2_9ce4_8422_2325_u64, bytes)
}

fn fnv1a_step(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Phase-by-phase latency and subprocess telemetry for one remote host connection (`#1413`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectPhaseTimings {
    pub discovery_ms: u64,
    pub auth_ms: u64,
    pub helper_check_ms: u64,
    pub helper_transfer_ms: u64,
    pub proxy_startup_ms: u64,
    pub hello_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_usable_thread_ms: Option<u64>,
    pub subprocess_count: u32,
    pub reused_cached_helper: bool,
    pub shared_in_flight: bool,
}

/// Handle passed to a single-flight connection attempt so it can observe interactive promotion
/// (`may_ask` promoted from silent -> interactive without restarting) and clean cancellation.
pub struct ConnectAttemptContext {
    may_ask: Arc<AtomicBool>,
    cancel_rx: oneshot::Receiver<()>,
}

impl ConnectAttemptContext {
    pub fn may_ask(&self) -> bool {
        self.may_ask.load(Ordering::Acquire)
    }

    pub fn may_ask_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.may_ask)
    }

    pub async fn cancelled(self) {
        let _ = self.cancel_rx.await;
    }

    pub fn into_parts(self) -> (Arc<AtomicBool>, oneshot::Receiver<()>) {
        (self.may_ask, self.cancel_rx)
    }
}

struct ActiveAttempt<T> {
    attempt_id: u64,
    waiters: Arc<AtomicUsize>,
    may_ask: Arc<AtomicBool>,
    rx: watch::Receiver<Option<Result<T, HostConnectError>>>,
    cancel_tx: Arc<Mutex<Option<oneshot::Sender<()>>>>,
}

/// Process-local single-flight coordinator sharing identical in-flight connection attempts
/// with independent waiter cancellation and silent-to-interactive promotion (`#1413`).
pub struct SharedConnectGate<T: Clone + Send + Sync + 'static> {
    next_id: AtomicU64,
    active: Arc<Mutex<HashMap<ConnectDedupeKey, ActiveAttempt<T>>>>,
}

impl<T: Clone + Send + Sync + 'static> Default for SharedConnectGate<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Clone + Send + Sync + 'static> SharedConnectGate<T> {
    pub fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            active: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn in_flight_count(&self) -> usize {
        self.active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    pub fn has_in_flight_for_host(&self, host_key: &str) -> bool {
        self.active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .any(|k| k.host_key == host_key)
    }

    /// Cancels all active connection attempts belonging to `host_key` (for explicit disconnect).
    pub fn cancel_host(&self, host_key: &str) -> usize {
        let removed: Vec<ActiveAttempt<T>> = {
            let mut map = self.active.lock().unwrap_or_else(PoisonError::into_inner);
            let keys: Vec<ConnectDedupeKey> = map
                .keys()
                .filter(|k| k.host_key == host_key)
                .cloned()
                .collect();
            keys.into_iter().filter_map(|k| map.remove(&k)).collect()
        };
        let count = removed.len();
        for attempt in removed {
            if let Some(tx) = attempt
                .cancel_tx
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
            {
                let _ = tx.send(());
            }
        }
        count
    }

    /// Joins an active connection attempt matching `key` or starts a new one.
    /// Returns `(value, joined_existing)`. Dropping one waiter never cancels the shared attempt
    /// until the last waiter leaves.
    pub async fn join_or_start<F, Fut>(
        &self,
        key: ConnectDedupeKey,
        may_ask: bool,
        start: F,
    ) -> Result<(T, bool), HostConnectError>
    where
        F: FnOnce(ConnectAttemptContext) -> Fut,
        Fut: Future<Output = Result<T, HostConnectError>> + Send + 'static,
    {
        let (attempt_id, waiters, mut rx, cancel_tx, joined_existing) = {
            let mut map = self.active.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(existing) = map.get(&key) {
                existing.waiters.fetch_add(1, Ordering::AcqRel);
                if may_ask {
                    existing.may_ask.store(true, Ordering::Release);
                }
                (
                    existing.attempt_id,
                    Arc::clone(&existing.waiters),
                    existing.rx.clone(),
                    Arc::clone(&existing.cancel_tx),
                    true,
                )
            } else {
                let attempt_id = self.next_id.fetch_add(1, Ordering::Relaxed);
                let waiters = Arc::new(AtomicUsize::new(1));
                let may_ask_flag = Arc::new(AtomicBool::new(may_ask));
                let (tx, rx) = watch::channel(None);
                let (cancel_sender, cancel_rx) = oneshot::channel();
                let cancel_tx = Arc::new(Mutex::new(Some(cancel_sender)));
                map.insert(
                    key.clone(),
                    ActiveAttempt {
                        attempt_id,
                        waiters: Arc::clone(&waiters),
                        may_ask: Arc::clone(&may_ask_flag),
                        rx: rx.clone(),
                        cancel_tx: Arc::clone(&cancel_tx),
                    },
                );
                let active_c = Arc::clone(&self.active);
                let key_c = key.clone();
                let ctx = ConnectAttemptContext {
                    may_ask: may_ask_flag,
                    cancel_rx,
                };
                let fut = start(ctx);
                tokio::spawn(async move {
                    let result = fut.await;
                    {
                        let mut map = active_c.lock().unwrap_or_else(PoisonError::into_inner);
                        if map.get(&key_c).is_some_and(|a| a.attempt_id == attempt_id) {
                            map.remove(&key_c);
                        }
                    }
                    let _ = tx.send(Some(result));
                });
                (attempt_id, waiters, rx, cancel_tx, false)
            }
        };

        let _guard = WaiterGuard {
            active: Arc::clone(&self.active),
            key,
            attempt_id,
            waiters,
            cancel_tx,
        };

        loop {
            if let Some(result) = rx.borrow().clone() {
                return result.map(|val| (val, joined_existing));
            }
            if rx.changed().await.is_err() {
                return Err(HostConnectError::SignInCancelled);
            }
        }
    }
}

struct WaiterGuard<T: Clone + Send + Sync + 'static> {
    active: Arc<Mutex<HashMap<ConnectDedupeKey, ActiveAttempt<T>>>>,
    key: ConnectDedupeKey,
    attempt_id: u64,
    waiters: Arc<AtomicUsize>,
    cancel_tx: Arc<Mutex<Option<oneshot::Sender<()>>>>,
}

impl<T: Clone + Send + Sync + 'static> Drop for WaiterGuard<T> {
    fn drop(&mut self) {
        if self.waiters.fetch_sub(1, Ordering::AcqRel) == 1 {
            let mut map = self.active.lock().unwrap_or_else(PoisonError::into_inner);
            if map
                .get(&self.key)
                .is_some_and(|a| a.attempt_id == self.attempt_id)
            {
                map.remove(&self.key);
            }
            drop(map);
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
