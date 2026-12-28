use std::collections::HashSet;
use std::mem::discriminant;

use sage_acp_service::{ArtifactChange, ArtifactsNotice};
use sage_host_protocol::event::{HostEvent, WireArtifactChange, WireArtifactsNotice};

use super::{BackendEvent, RuntimeEvent};

pub fn coalesce_runtime_events(mut events: Vec<RuntimeEvent>) -> Vec<RuntimeEvent> {
    let mut seen_host = HashSet::new();
    let mut seen_local = HashSet::new();
    events.reverse();
    events.retain(|ev| match ev {
        RuntimeEvent::Host(env) => host_replaced_by_newer(&env.event)
            .is_none_or(|of| seen_host.insert((env.host_id, discriminant(&env.event), of))),
        RuntimeEvent::ConnectionChanged
        | RuntimeEvent::ConnectingStep
        | RuntimeEvent::SignInQuestionsChanged => true,
        RuntimeEvent::Local(ev) => {
            replaced_by_newer(ev).is_none_or(|of| seen_local.insert((discriminant(ev), of)))
        }
    });
    events.reverse();
    events
}

pub fn coalesce_backend_events(mut events: Vec<BackendEvent>) -> Vec<BackendEvent> {
    let mut seen = HashSet::new();
    events.reverse();
    events.retain(|event| {
        replaced_by_newer(event).is_none_or(|of| seen.insert((discriminant(event), of)))
    });
    events.reverse();
    events
}

fn host_replaced_by_newer(event: &HostEvent) -> Option<[Option<String>; 2]> {
    let of = |id: &String| Some(id.clone());
    match event {
        HostEvent::ProjectionChanged {
            project_id,
            chat_id,
        }
        | HostEvent::ArtifactsChanged {
            project_id,
            chat_id,
        }
        | HostEvent::SubthreadsChanged {
            project_id,
            parent_chat_id: chat_id,
        } => Some([of(project_id), of(chat_id)]),
        HostEvent::ArtifactsNotice(WireArtifactsNotice {
            chat_id,
            change: WireArtifactChange::Writing { artifact },
            ..
        }) => Some([of(chat_id), of(&artifact.tool_call_id)]),
        HostEvent::HarnessModelsReady { harness_id, .. } => Some([of(harness_id), None]),
        HostEvent::RepoStateChanged { project_id } => Some([project_id.clone(), None]),
        HostEvent::Resync
        | HostEvent::HarnessesUpdated
        | HostEvent::CommandsChanged
        | HostEvent::McpServersChanged
        | HostEvent::PinnedAppsChanged
        | HostEvent::QuotaUpdated(_)
        | HostEvent::ComputerLoad { .. }
        | HostEvent::RemotePortsChanged { .. } => Some([None, None]),
        HostEvent::CloneProgress { clone_id, .. } => Some([Some(clone_id.clone()), None]),
        HostEvent::OpenRequestsChanged
        | HostEvent::ArtifactsNotice(_)
        | HostEvent::HarnessRefreshFinished { .. }
        | HostEvent::QuotaProbeFinished { .. }
        | HostEvent::SteerAccepted { .. }
        | HostEvent::SteerFallback { .. }
        | HostEvent::SendFailed { .. }
        | HostEvent::Toast { .. }
        | HostEvent::OpenExternalUrl { .. }
        | HostEvent::TerminalEnded { .. }
        | HostEvent::BrowserMcpCommand { .. }
        | HostEvent::BrowserTabLifecycle { .. }
        | HostEvent::HostShuttingDown { .. } => None,
    }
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
        | BackendEvent::McpServersChanged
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
        | BackendEvent::VoiceModelMissing { .. }
        | BackendEvent::SteerAccepted { .. }
        | BackendEvent::SteerFallback { .. }
        | BackendEvent::SendFailed { .. }
        | BackendEvent::Toast { .. } => None,
    }
}

pub(crate) fn wire_to_artifacts_notice(
    notice: sage_host_protocol::event::WireArtifactsNotice,
) -> sage_acp_service::ArtifactsNotice {
    use sage_core::artifacts::ArtifactKind;
    use sage_host_protocol::event::WireArtifactChange;

    let change = match notice.change {
        WireArtifactChange::Writing { artifact } => {
            sage_acp_service::ArtifactChange::Writing(sage_acp_core::UnsavedArtifact {
                tool_call_id: artifact.tool_call_id,
                artifact_id: artifact.artifact_id,
                title: artifact.title,
                kind: artifact
                    .kind
                    .as_deref()
                    .and_then(|k| ArtifactKind::parse(k).ok()),
                language: artifact.language,
                content: artifact.content,
                open: artifact.open,
                is_patch: artifact.is_patch,
            })
        }
        WireArtifactChange::Saved {
            artifact_id,
            version,
        } => sage_acp_service::ArtifactChange::Saved {
            artifact_id,
            version,
        },
        WireArtifactChange::Refused => sage_acp_service::ArtifactChange::Refused,
    };
    sage_acp_service::ArtifactsNotice {
        project_id: notice.project_id,
        chat_id: notice.chat_id,
        change,
    }
}
