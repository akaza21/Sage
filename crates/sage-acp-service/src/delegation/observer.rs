use std::sync::Arc;

use sage_acp_core::ProjectionChangedV1;
use sage_acp_runtime::{NotificationRecovery, NotificationSink, NotificationSinkFuture};

use super::supervisor_handle::DelegationHandle;

pub struct DelegationObserver {
    inner: Arc<dyn NotificationSink>,
    handle: DelegationHandle,
}

impl DelegationObserver {
    pub fn new(inner: Arc<dyn NotificationSink>, handle: DelegationHandle) -> Self {
        Self { inner, handle }
    }
}

impl NotificationSink for DelegationObserver {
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
