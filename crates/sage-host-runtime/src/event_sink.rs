//! Projection notification sink and open-request watch state for `LocalHostEngine`.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

use sage_acp_core::ProjectionChangedV1;
use sage_acp_runtime::{
    NotificationError, NotificationRecovery, NotificationSink, NotificationSinkFuture,
};
use sage_host_protocol::event::HostEvent;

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
            (self.emit)(HostEvent::ProjectionChanged {
                project_id: event.project_id.as_str().to_owned(),
                chat_id: event.chat_id.as_str().to_owned(),
            });
        }
    }

    fn observe_recovery_required(&self, _reason: NotificationRecovery) {
        (self.emit)(HostEvent::Resync);
    }

    fn publish<'a>(&'a self, event: ProjectionChangedV1) -> NotificationSinkFuture<'a> {
        let emit = Arc::clone(&self.emit);
        Box::pin(async move {
            emit(HostEvent::ProjectionChanged {
                project_id: event.project_id.as_str().to_owned(),
                chat_id: event.chat_id.as_str().to_owned(),
            });
            Ok::<(), NotificationError>(())
        })
    }
}
