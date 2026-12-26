//! Coalescing helper for draining bursts of `BackendEvent` messages in one UI turn.

use sage_core::sync::lock;
use std::collections::HashSet;
use std::mem::discriminant;
use std::sync::{Arc, Mutex};

use sage_acp_core::ProjectionChangedV1;
use sage_acp_runtime::{
    NotificationError, NotificationRecovery, NotificationSink, NotificationSinkFuture,
};
use sage_acp_service::{ArtifactChange, ArtifactsNotice};
use tokio::sync::broadcast;

use super::BackendEvent;
use super::open_requests::OpenRequestWatch;

pub(super) struct GpuiProjectionSink {
    pub(super) tx: broadcast::Sender<BackendEvent>,
    pub(super) active_project_id: Arc<Mutex<Option<String>>>,
    pub(super) open_request_watch: Arc<OpenRequestWatch>,
}

fn projection_changed(event: &ProjectionChangedV1) -> BackendEvent {
    BackendEvent::ProjectionChanged {
        project_id: event.project_id.as_str().to_owned(),
        chat_id: event.chat_id.as_str().to_owned(),
    }
}

impl NotificationSink for GpuiProjectionSink {
    fn observe_committed_projection(&self, event: &ProjectionChangedV1) {
        if self.open_request_watch.committed(event.chat_id.as_str()) {
            let _ = self.tx.send(BackendEvent::OpenRequestsChanged);
        }
    }

    fn observe_turn_notice(&self, event: &ProjectionChangedV1) {
        if self
            .open_request_watch
            .may_have_opened(event.chat_id.as_str())
        {
            let _ = self.tx.send(BackendEvent::OpenRequestsChanged);
        }
        // Active-project events are delivered by `publish()`; only forward turn notices for
        // inactive projects whose `publish()` is suppressed so background chats still update.
        let is_active = lock(&self.active_project_id).as_deref() == Some(event.project_id.as_str());
        if !is_active {
            let _ = self.tx.send(projection_changed(event));
        }
    }

    fn observe_recovery_required(&self, _reason: NotificationRecovery) {
        let _ = self.tx.send(BackendEvent::Resync);
    }

    fn publish<'a>(&'a self, event: ProjectionChangedV1) -> NotificationSinkFuture<'a> {
        let tx = self.tx.clone();
        Box::pin(async move {
            let _ = tx.send(projection_changed(&event));
            Ok::<(), NotificationError>(())
        })
    }
}

/// Coalesces a drained burst of `BackendEvent`s while preserving causal order for discrete events.
///
/// - Deduplicates `ProjectionChanged` by `(project_id, chat_id)`.
/// - Collapses repeated `Resync`, `HarnessesUpdated`, `CommandsChanged`, and `PinnedAppsChanged`.
/// - Keeps only the newest `QuotaUpdated`, `VoiceProgress`, per-harness `HarnessModelsReady`,
///   and per-project `RepoStateChanged` (the handler re-reads the service snapshot).
pub fn coalesce_backend_events(mut events: Vec<BackendEvent>) -> Vec<BackendEvent> {
    let mut seen = HashSet::new();
    events.reverse();
    events.retain(|event| {
        replaced_by_newer(event).is_none_or(|of| seen.insert((discriminant(event), of)))
    });
    events.reverse();
    events
}

fn replaced_by_newer(event: &BackendEvent) -> Option<[Option<String>; 2]> {
    let of = |id: &String| Some(id.clone());
    match event {
        BackendEvent::ProjectionChanged {
            project_id,
            chat_id,
        }
        | BackendEvent::ArtifactsChanged {
            project_id,
            chat_id,
        }
        | BackendEvent::SubthreadsChanged {
            project_id,
            parent_chat_id: chat_id,
        } => Some([of(project_id), of(chat_id)]),
        BackendEvent::ArtifactsNotice(ArtifactsNotice {
            chat_id,
            change: ArtifactChange::Writing(artifact),
            ..
        }) => Some([of(chat_id), of(&artifact.tool_call_id)]),
        BackendEvent::HarnessModelsReady { harness_id, .. } => Some([of(harness_id), None]),
        BackendEvent::RepoStateChanged { project_id } => Some([project_id.clone(), None]),
        BackendEvent::Resync
        | BackendEvent::HarnessesUpdated
        | BackendEvent::CommandsChanged
        | BackendEvent::PinnedAppsChanged
        | BackendEvent::QuotaUpdated(_)
        | BackendEvent::VoiceProgress(_) => Some([None, None]),
        BackendEvent::OpenRequestsChanged
        | BackendEvent::ArtifactsNotice(_)
        | BackendEvent::HarnessRefreshFinished { .. }
        | BackendEvent::QuotaProbeFinished { .. }
        | BackendEvent::VoiceDownloadFinished(_)
        | BackendEvent::VoiceDictationEvent { .. }
        | BackendEvent::VoiceDictationEnded { .. }
        | BackendEvent::SteerAccepted { .. }
        | BackendEvent::SteerFallback { .. }
        | BackendEvent::SendFailed { .. }
        | BackendEvent::Toast { .. } => None,
    }
}
