use sage_core::sync::lock;
use std::collections::HashMap;
#[cfg(any(test, debug_assertions, feature = "test-support"))]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sage_acp_core::ProjectionChangedV1;
use sage_acp_runtime::{
    NotificationRecovery, NotificationSink, NotificationSinkFuture, StreamTextDelta,
};
use tokio::time::Instant;

use super::supervisor_handle::DelegationHandle;

const PROGRESS_FORWARD_INTERVAL: Duration = Duration::from_secs(5);

pub struct DelegationObserver {
    inner: Arc<dyn NotificationSink>,
    handle: DelegationHandle,
    last_forwarded: Mutex<HashMap<String, Instant>>,
    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    forwarded_progress: AtomicUsize,
}

impl DelegationObserver {
    pub fn new(inner: Arc<dyn NotificationSink>, handle: DelegationHandle) -> Self {
        Self {
            inner,
            handle,
            last_forwarded: Mutex::new(HashMap::new()),
            #[cfg(any(test, debug_assertions, feature = "test-support"))]
            forwarded_progress: AtomicUsize::new(0),
        }
    }

    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    pub fn forwarded_progress_count(&self) -> usize {
        self.forwarded_progress.load(Ordering::Acquire)
    }

    fn should_forward_progress(&self, chat_id: &str) -> bool {
        let now = self.handle.now();
        let mut guard = lock(&self.last_forwarded);
        guard.retain(|id, _| id == chat_id || self.handle.is_tracked_active_child(id));
        if let Some(prev) = guard.get(chat_id)
            && now.saturating_duration_since(*prev) < PROGRESS_FORWARD_INTERVAL
        {
            return false;
        }
        guard.insert(chat_id.to_owned(), now);
        true
    }
}

impl NotificationSink for DelegationObserver {
    fn observe_committed_projection(&self, event: &ProjectionChangedV1) {
        let chat_id = event.chat_id.as_str();
        if self.handle.is_tracked_active_child(chat_id) && self.should_forward_progress(chat_id) {
            #[cfg(any(test, debug_assertions, feature = "test-support"))]
            self.forwarded_progress.fetch_add(1, Ordering::AcqRel);
            self.handle
                .notify_child_progress(event.project_id.as_str().to_owned(), chat_id.to_owned());
        }
        self.inner.observe_committed_projection(event);
    }

    fn observe_turn_notice(&self, event: &ProjectionChangedV1) {
        self.handle.notify_turn_notice(
            event.project_id.as_str().to_owned(),
            event.chat_id.as_str().to_owned(),
        );
        self.inner.observe_turn_notice(event);
    }

    fn observe_stream_delta(&self, delta: StreamTextDelta) {
        self.inner.observe_stream_delta(delta);
    }

    fn observe_recovery_required(&self, reason: NotificationRecovery) {
        self.inner.observe_recovery_required(reason);
    }

    fn publish<'a>(&'a self, event: ProjectionChangedV1) -> NotificationSinkFuture<'a> {
        self.inner.publish(event)
    }

    fn publish_with_delta_hint<'a>(
        &'a self,
        event: ProjectionChangedV1,
        text_delta_only: bool,
    ) -> NotificationSinkFuture<'a> {
        self.inner.publish_with_delta_hint(event, text_delta_only)
    }
}
