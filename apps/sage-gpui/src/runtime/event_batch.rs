//! Coalescing helper for draining bursts of `BackendEvent` messages in one UI turn.

use std::collections::HashSet;

use super::BackendEvent;

/// Coalesces a drained burst of `BackendEvent`s while preserving causal order for discrete events.
///
/// - Deduplicates `ProjectionChanged` by `(project_id, chat_id)`.
/// - Collapses repeated `Resync`, `HarnessesUpdated`, `CommandsChanged`, and `PinnedAppsChanged`.
/// - Keeps only the newest `QuotaUpdated`, `VoiceProgress`, and per-harness `HarnessModelsReady`.
pub fn coalesce_backend_events(events: Vec<BackendEvent>) -> Vec<BackendEvent> {
    if events.len() <= 1 {
        return events;
    }
    let mut seen_projections: HashSet<(String, String)> = HashSet::new();
    let mut seen_artifacts: HashSet<(String, String)> = HashSet::new();
    let mut seen_models: HashSet<String> = HashSet::new();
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
            BackendEvent::ChatPullRequestsUpdated { .. }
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
