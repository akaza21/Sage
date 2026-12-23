//! Bounded registry of in-flight cold-start ACP prompt dispatches so clicking Stop during
//! session startup aborts the pending Tokio task immediately without leaking handles.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

const MAX_IN_FLIGHT_SENDS: usize = 32;

type PendingSendKey = (usize, String);

struct InFlightSendHandle {
    cancelled: Arc<AtomicBool>,
    abort: tokio::task::AbortHandle,
}

fn in_flight_sends() -> &'static Mutex<HashMap<PendingSendKey, InFlightSendHandle>> {
    static REGISTRY: OnceLock<Mutex<HashMap<PendingSendKey, InFlightSendHandle>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) struct InFlightSendGuard {
    key: PendingSendKey,
    cancelled: Arc<AtomicBool>,
}

impl InFlightSendGuard {
    pub(super) fn new(runtime_ptr: usize, chat_id: String, cancelled: Arc<AtomicBool>) -> Self {
        Self {
            key: (runtime_ptr, chat_id),
            cancelled,
        }
    }
}

impl Drop for InFlightSendGuard {
    fn drop(&mut self) {
        let mut map = in_flight_sends()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if map
            .get(&self.key)
            .is_some_and(|h| Arc::ptr_eq(&h.cancelled, &self.cancelled))
        {
            map.remove(&self.key);
        }
    }
}

pub(super) fn register_in_flight_send(
    runtime_ptr: usize,
    chat_id: String,
    cancelled: Arc<AtomicBool>,
    abort: tokio::task::AbortHandle,
) {
    let key = (runtime_ptr, chat_id);
    let mut map = in_flight_sends()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if map.len() >= MAX_IN_FLIGHT_SENDS
        && !map.contains_key(&key)
        && let Some(evict) = map.keys().next().cloned()
    {
        map.remove(&evict);
    }
    map.insert(key, InFlightSendHandle { cancelled, abort });
}

pub(super) fn is_send_in_flight(runtime_ptr: usize, chat_id: &str) -> bool {
    in_flight_sends()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&(runtime_ptr, chat_id.to_owned()))
        .is_some_and(|send| !send.abort.is_finished())
}

pub(super) fn cancel_in_flight_send(runtime_ptr: usize, chat_id: &str) -> bool {
    let key = (runtime_ptr, chat_id.to_owned());
    let handle = in_flight_sends()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&key);
    if let Some(h) = handle {
        h.cancelled.store(true, Ordering::Release);
        h.abort.abort();
        true
    } else {
        false
    }
}
