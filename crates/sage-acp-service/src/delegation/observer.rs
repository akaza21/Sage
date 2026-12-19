use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sage_acp_core::ProjectionChangedV1;
use sage_acp_runtime::{NotificationRecovery, NotificationSink, NotificationSinkFuture};

use super::supervisor_handle::DelegationHandle;

const PROGRESS_FORWARD_INTERVAL: Duration = Duration::from_secs(5);

pub struct DelegationObserver {
    inner: Arc<dyn NotificationSink>,
    handle: DelegationHandle,
    min_interval: Duration,
    last_forwarded: Mutex<HashMap<String, Instant>>,
}

impl DelegationObserver {
    pub fn new(inner: Arc<dyn NotificationSink>, handle: DelegationHandle) -> Self {
        Self {
            inner,
            handle,
            min_interval: PROGRESS_FORWARD_INTERVAL,
            last_forwarded: Mutex::new(HashMap::new()),
        }
    }

    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    pub fn with_min_interval(
        inner: Arc<dyn NotificationSink>,
        handle: DelegationHandle,
        min_interval: Duration,
    ) -> Self {
        Self {
            inner,
            handle,
            min_interval,
            last_forwarded: Mutex::new(HashMap::new()),
        }
    }

    fn should_forward_progress(&self, chat_id: &str) -> bool {
        if self.min_interval.is_zero() {
            return true;
        }
        let now = Instant::now();
        let mut guard = self
            .last_forwarded
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|id, _| id == chat_id || self.handle.is_tracked_active_child(id));
        if let Some(prev) = guard.get(chat_id)
            && now.saturating_duration_since(*prev) < self.min_interval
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

    fn observe_recovery_required(&self, reason: NotificationRecovery) {
        self.inner.observe_recovery_required(reason);
    }

    fn publish<'a>(&'a self, event: ProjectionChangedV1) -> NotificationSinkFuture<'a> {
        self.inner.publish(event)
    }
}
