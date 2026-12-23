//! Bounded registry of prompt sends, so clicking Stop during session startup ends the send
//! and whatever it already started, without leaking handles.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use tokio::task::{AbortHandle, JoinHandle};

const MAX_TRACKED_SENDS: usize = 32;

type SendKey = (usize, String);

pub(super) struct TrackedSend {
    pub project_id: String,
    pub cancelled: Arc<AtomicBool>,
    pub delivery: AbortHandle,
    pub report: JoinHandle<()>,
}

impl TrackedSend {
    pub(super) async fn end(self) -> String {
        self.cancelled.store(true, Ordering::Release);
        self.delivery.abort();
        let _ = self.report.await;
        self.project_id
    }
}

fn tracked_sends() -> MutexGuard<'static, HashMap<SendKey, TrackedSend>> {
    static REGISTRY: OnceLock<Mutex<HashMap<SendKey, TrackedSend>>> = OnceLock::new();
    REGISTRY
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn track_send(runtime_ptr: usize, chat_id: String, send: TrackedSend) {
    let mut sends = tracked_sends();
    if sends.len() >= MAX_TRACKED_SENDS {
        sends.retain(|_, send| !send.report.is_finished());
    }
    if sends.len() >= MAX_TRACKED_SENDS
        && let Some(evict) = sends.keys().next().cloned()
    {
        sends.remove(&evict);
    }
    sends.insert((runtime_ptr, chat_id), send);
}

pub(super) fn is_send_in_flight(runtime_ptr: usize, chat_id: &str) -> bool {
    tracked_sends()
        .get(&(runtime_ptr, chat_id.to_owned()))
        .is_some_and(|send| !send.delivery.is_finished())
}

pub(super) fn take_send(runtime_ptr: usize, chat_id: &str) -> Option<TrackedSend> {
    tracked_sends().remove(&(runtime_ptr, chat_id.to_owned()))
}
