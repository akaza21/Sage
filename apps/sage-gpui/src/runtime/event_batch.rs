//! Coalescing helper for draining bursts of `BackendEvent` messages in one UI turn.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use sage_acp_core::ProjectionChangedV1;
use sage_acp_runtime::{
    NotificationError, NotificationRecovery, NotificationSink, NotificationSinkFuture,
};
use sage_domain::chat::ProjectLayoutRequest;
use tokio::sync::broadcast;

use super::BackendEvent;
use super::open_requests::OpenRequestWatch;

pub(super) struct GpuiProjectionSink {
    pub(super) tx: broadcast::Sender<BackendEvent>,
    pub(super) active_project_id: Arc<Mutex<Option<String>>>,
    pub(super) last_layout: Arc<Mutex<Option<ProjectLayoutRequest>>>,
    pub(super) open_request_watch: Arc<OpenRequestWatch>,
}

impl GpuiProjectionSink {
    fn invalidate_layout(&self) {
        *self
            .last_layout
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
}

impl NotificationSink for GpuiProjectionSink {
    fn observe_committed_projection(&self, event: &ProjectionChangedV1) {
        if self.open_request_watch.committed(event.chat_id.as_str()) {
            let _ = self.tx.send(BackendEvent::OpenRequestsChanged);
        }
    }

    fn observe_turn_notice(&self, event: &ProjectionChangedV1) {
        self.invalidate_layout();
        if self
            .open_request_watch
            .may_have_opened(event.chat_id.as_str())
        {
            let _ = self.tx.send(BackendEvent::OpenRequestsChanged);
        }
        // Active-project events are delivered by `publish()`; only forward turn notices for
        // inactive projects whose `publish()` is suppressed so background chats still update.
        let is_active = self
            .active_project_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_deref()
            == Some(event.project_id.as_str());
        if !is_active {
            let _ = self.tx.send(BackendEvent::ProjectionChanged {
                project_id: event.project_id.as_str().to_owned(),
                chat_id: event.chat_id.as_str().to_owned(),
            });
        }
    }

    fn observe_recovery_required(&self, _reason: NotificationRecovery) {
        self.invalidate_layout();
        let _ = self.tx.send(BackendEvent::Resync);
    }

    fn publish<'a>(&'a self, event: ProjectionChangedV1) -> NotificationSinkFuture<'a> {
        self.invalidate_layout();
        let tx = self.tx.clone();
        Box::pin(async move {
            let _ = tx.send(BackendEvent::ProjectionChanged {
                project_id: event.project_id.as_str().to_owned(),
                chat_id: event.chat_id.as_str().to_owned(),
            });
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
pub fn coalesce_backend_events(events: Vec<BackendEvent>) -> Vec<BackendEvent> {
    if events.len() <= 1 {
        return events;
    }
    let mut seen_projections: HashSet<(String, String)> = HashSet::new();
    let mut seen_artifacts: HashSet<(String, String)> = HashSet::new();
    let mut seen_subthreads: HashSet<(String, String)> = HashSet::new();
    let mut seen_models: HashSet<String> = HashSet::new();
    let mut seen_repo_state: HashSet<Option<String>> = HashSet::new();
    let mut seen_resync = false;
    let mut seen_harnesses = false;
    let mut seen_commands = false;
    let mut seen_pinned = false;
    let mut seen_quota = false;
    let mut seen_voice_progress = false;

    // Walk newest-to-oldest so "keep latest" naturally preserves the final position and payload.
    let mut kept_rev = Vec::with_capacity(events.len());
    for ev in events.into_iter().rev() {
        let keep = match &ev {
            BackendEvent::ProjectionChanged {
                project_id,
                chat_id,
            } => seen_projections.insert((project_id.clone(), chat_id.clone())),
            BackendEvent::ArtifactsChanged {
                project_id,
                chat_id,
            } => seen_artifacts.insert((project_id.clone(), chat_id.clone())),
            BackendEvent::SubthreadsChanged {
                project_id,
                parent_chat_id,
            } => seen_subthreads.insert((project_id.clone(), parent_chat_id.clone())),
            BackendEvent::Resync => {
                let first = !seen_resync;
                seen_resync = true;
                first
            }
            BackendEvent::HarnessesUpdated => {
                let first = !seen_harnesses;
                seen_harnesses = true;
                first
            }
            BackendEvent::HarnessModelsReady { harness_id, .. } => {
                seen_models.insert(harness_id.clone())
            }
            BackendEvent::CommandsChanged => {
                let first = !seen_commands;
                seen_commands = true;
                first
            }
            BackendEvent::PinnedAppsChanged => {
                let first = !seen_pinned;
                seen_pinned = true;
                first
            }
            BackendEvent::QuotaUpdated(_) => {
                let first = !seen_quota;
                seen_quota = true;
                first
            }
            BackendEvent::VoiceProgress(_) => {
                let first = !seen_voice_progress;
                seen_voice_progress = true;
                first
            }
            BackendEvent::RepoStateChanged { project_id } => {
                seen_repo_state.insert(project_id.clone())
            }
            BackendEvent::OpenRequestsChanged
            | BackendEvent::HarnessRefreshFinished { .. }
            | BackendEvent::QuotaProbeFinished { .. }
            | BackendEvent::VoiceDownloadFinished(_)
            | BackendEvent::VoiceDictationEvent { .. }
            | BackendEvent::VoiceDictationEnded { .. }
            | BackendEvent::SteerAccepted { .. }
            | BackendEvent::SteerFallback { .. }
            | BackendEvent::SendFailed { .. }
            | BackendEvent::Toast { .. } => true,
        };
        if keep {
            kept_rev.push(ev);
        }
    }
    kept_rev.reverse();
    kept_rev
}
