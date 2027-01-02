//! Projection notification sink and open-request watch state for `LocalHostEngine`.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

use sage_acp_core::ProjectionChangedV1;
use sage_acp_runtime::{
    NotificationError, NotificationRecovery, NotificationSink, NotificationSinkFuture,
    StreamTextDelta, StreamTextDeltaKind,
};
use sage_host_protocol::event::{
    ChatStreamDelta, ChatStreamDeltaKind, HostEvent, MAX_STREAM_DELTA_BYTES,
};

#[derive(Default)]
pub(crate) struct OpenRequestWatch {
    watched: Mutex<Watched>,
    load: Mutex<()>,
}

#[derive(Default)]
struct Watched {
    chats: HashSet<String>,
    announced: bool,
}

impl OpenRequestWatch {
    pub(crate) fn may_have_opened(&self, chat_id: &str) -> bool {
        let mut watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
        watched.chats.insert(chat_id.to_owned());
        !std::mem::replace(&mut watched.announced, true)
    }

    pub(crate) fn committed(&self, chat_id: &str) -> bool {
        let mut watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
        watched.chats.contains(chat_id) && !std::mem::replace(&mut watched.announced, true)
    }

    pub(crate) fn begin_load(&self) -> std::sync::MutexGuard<'_, ()> {
        let guard = self.load.lock().unwrap_or_else(PoisonError::into_inner);
        self.watched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .announced = false;
        guard
    }

    pub(crate) fn finish_load(&self, chat_ids: HashSet<String>) {
        let mut watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
        if !watched.announced {
            watched.chats = chat_ids;
        }
    }
}

pub(crate) struct HostProjectionSink {
    pub(crate) emit: Arc<dyn Fn(HostEvent) + Send + Sync>,
    pub(crate) active_project_id: Arc<Mutex<Option<String>>>,
    pub(crate) open_request_watch: Arc<OpenRequestWatch>,
}

impl NotificationSink for HostProjectionSink {
    fn observe_committed_projection(&self, event: &ProjectionChangedV1) {
        if self.open_request_watch.committed(event.chat_id.as_str()) {
            (self.emit)(HostEvent::OpenRequestsChanged);
        }
    }

    fn observe_turn_notice(&self, event: &ProjectionChangedV1) {
        if self
            .open_request_watch
            .may_have_opened(event.chat_id.as_str())
        {
            (self.emit)(HostEvent::OpenRequestsChanged);
        }
        let is_active = self
            .active_project_id
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_deref()
            == Some(event.project_id.as_str());
        if !is_active {
            (self.emit)(HostEvent::projection_changed(
                event.project_id.as_str(),
                event.chat_id.as_str(),
            ));
        }
    }

    fn observe_stream_delta(&self, delta: StreamTextDelta) {
        if delta.delta_text.is_empty() || delta.delta_text.len() > MAX_STREAM_DELTA_BYTES {
            return;
        }
        (self.emit)(HostEvent::ChatStreamDelta(ChatStreamDelta {
            project_id: delta.project_id.as_str().to_owned(),
            chat_id: delta.chat_id.as_str().to_owned(),
            turn_id: delta.turn_id.as_str().to_owned(),
            item_id: delta.item_id.as_str().to_owned(),
            delta_kind: match delta.kind {
                StreamTextDeltaKind::AssistantText => ChatStreamDeltaKind::AssistantText,
                StreamTextDeltaKind::ThoughtSummary => ChatStreamDeltaKind::ThoughtSummary,
            },
            base_revision: delta.base_revision.get(),
            item_revision: delta.item_revision.get(),
            projection_revision: delta.projection_revision.get(),
            base_byte_len: delta.base_byte_len,
            delta_text: delta.delta_text,
        }));
    }

    fn observe_recovery_required(&self, _reason: NotificationRecovery) {
        (self.emit)(HostEvent::Resync);
    }

    fn publish<'a>(&'a self, event: ProjectionChangedV1) -> NotificationSinkFuture<'a> {
        self.publish_with_delta_hint(event, false)
    }

    fn publish_with_delta_hint<'a>(
        &'a self,
        event: ProjectionChangedV1,
        text_delta_only: bool,
    ) -> NotificationSinkFuture<'a> {
        let emit = Arc::clone(&self.emit);
        Box::pin(async move {
            emit(HostEvent::ProjectionChanged {
                project_id: event.project_id.as_str().to_owned(),
                chat_id: event.chat_id.as_str().to_owned(),
                projection_revision: Some(event.projection_revision.get()),
                text_delta_only,
            });
            Ok::<(), NotificationError>(())
        })
    }
}
