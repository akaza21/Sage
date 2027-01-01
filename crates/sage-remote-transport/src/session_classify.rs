//! Request lane classification, cache invalidation predicates, and reconnect jitter helpers.

use std::time::Duration;

use sage_host_protocol::event::HostEvent;
use sage_host_protocol::frame::RpcLane;
use sage_host_protocol::rpc::{
    ArtifactOpRequest, GitOpRequest, HostRequest, SessionOpRequest, TerminalOpRequest,
    WorkspaceOpRequest,
};

pub(crate) fn lane_for_request(req: &HostRequest) -> RpcLane {
    match req {
        HostRequest::ReadChanges { read, .. } => lane_for_request(read),
        HostRequest::ResyncSnapshot { .. }
        | HostRequest::SteerTurn { .. }
        | HostRequest::CancelTurn { .. }
        | HostRequest::ResolvePermission { .. }
        | HostRequest::ResolveBrowserPermission { .. }
        | HostRequest::BrowserMcpReply { .. }
        | HostRequest::BrowserTabSync { .. }
        | HostRequest::SetShownChats { .. }
        | HostRequest::SetMaxAccessMode { .. }
        | HostRequest::HostStatus
        | HostRequest::GracefulStop { .. }
        | HostRequest::TerminalOp(TerminalOpRequest::Resize { .. })
        | HostRequest::GitOp(GitOpRequest::CancelClone { .. }) => RpcLane::Control,
        HostRequest::Bootstrap
        | HostRequest::LoadChatPage { .. }
        | HostRequest::LoadThreadMembers { .. }
        | HostRequest::CreateProject { .. }
        | HostRequest::SwitchProject { .. }
        | HostRequest::AddProjectRoot { .. }
        | HostRequest::CreateChat { .. }
        | HostRequest::MoveChat { .. }
        | HostRequest::ArchiveChat { .. }
        | HostRequest::RestoreChat { .. }
        | HostRequest::RemoveProject { .. }
        | HostRequest::DeleteChat { .. }
        | HostRequest::SendPrompt { .. }
        | HostRequest::ForkChat { .. }
        | HostRequest::RewindChat { .. }
        | HostRequest::ListOpenRequests
        | HostRequest::ListDelegatedSubthreads { .. }
        | HostRequest::ApproveSubthread { .. }
        | HostRequest::DeclineSubthread { .. }
        | HostRequest::CancelSubthread { .. }
        | HostRequest::SessionOp(_)
        | HostRequest::TerminalOp(_) => RpcLane::Reply,
        HostRequest::ListThreads { .. }
        | HostRequest::LoadThreadMembersBatch { .. }
        | HostRequest::ArtifactOp(_)
        | HostRequest::DiscoverHarnesses { .. }
        | HostRequest::ListModels { .. }
        | HostRequest::SlashCatalog { .. }
        | HostRequest::ProbeQuota { .. }
        | HostRequest::WorkspaceOp(_)
        | HostRequest::GitOp(_)
        | HostRequest::ListDevPorts
        | HostRequest::OpenTunnel { .. }
        | HostRequest::CloseTunnel { .. }
        | HostRequest::StagePromptAttachment { .. } => RpcLane::Data,
    }
}

pub(crate) fn is_invalidating_event(event: &HostEvent) -> bool {
    matches!(
        event,
        HostEvent::ProjectionChanged { .. }
            | HostEvent::ArtifactsChanged { .. }
            | HostEvent::SubthreadsChanged { .. }
            | HostEvent::OpenRequestsChanged
            | HostEvent::HarnessesUpdated
            | HostEvent::CommandsChanged
            | HostEvent::McpServersChanged
            | HostEvent::PinnedAppsChanged
            | HostEvent::RepoStateChanged { .. }
            | HostEvent::Resync
    )
}

pub(crate) fn is_mutating_request(req: &HostRequest) -> bool {
    !matches!(
        req,
        HostRequest::ReadChanges { .. }
            | HostRequest::Bootstrap
            | HostRequest::ResyncSnapshot { .. }
            | HostRequest::LoadChatPage { .. }
            | HostRequest::LoadThreadMembers { .. }
            | HostRequest::ListThreads { .. }
            | HostRequest::LoadThreadMembersBatch { .. }
            | HostRequest::ListOpenRequests
            | HostRequest::ListDelegatedSubthreads { .. }
            | HostRequest::DiscoverHarnesses { refresh: false }
            | HostRequest::ListModels { .. }
            | HostRequest::SlashCatalog { .. }
            | HostRequest::ProbeQuota { .. }
            | HostRequest::ListDevPorts
            | HostRequest::HostStatus
            | HostRequest::OpenTunnel { .. }
            | HostRequest::CloseTunnel { .. }
            | HostRequest::TerminalOp(_)
            | HostRequest::ArtifactOp(
                ArtifactOpRequest::List { .. }
                    | ArtifactOpRequest::ListDigests { .. }
                    | ArtifactOpRequest::Search { .. }
                    | ArtifactOpRequest::SearchChat { .. }
                    | ArtifactOpRequest::Read { .. }
                    | ArtifactOpRequest::ReadBlob { .. }
            )
            | HostRequest::WorkspaceOp(
                WorkspaceOpRequest::Browse { .. }
                    | WorkspaceOpRequest::ReadText { .. }
                    | WorkspaceOpRequest::ReadImage { .. }
                    | WorkspaceOpRequest::ReadPreview { .. }
                    | WorkspaceOpRequest::EditorOpen { .. }
                    | WorkspaceOpRequest::EditorOpenTransferBegin { .. }
                    | WorkspaceOpRequest::EditorOpenTransferChunk { .. }
                    | WorkspaceOpRequest::EditorFileOnDisk { .. }
                    | WorkspaceOpRequest::CheckFolderCanBeTrashed { .. }
                    | WorkspaceOpRequest::Search { .. }
                    | WorkspaceOpRequest::FindFiles { .. }
                    | WorkspaceOpRequest::QuickOpenIndex { .. }
                    | WorkspaceOpRequest::ClassifyWorkspacePaths { .. }
                    | WorkspaceOpRequest::ProjectRootPaths { .. }
                    | WorkspaceOpRequest::ListRemoteDirs { .. }
            )
            | HostRequest::GitOp(
                GitOpRequest::Status { .. }
                    | GitOpRequest::Diff { .. }
                    | GitOpRequest::Branches { .. }
                    | GitOpRequest::Worktrees { .. }
                    | GitOpRequest::FileHistory { .. }
            )
            | HostRequest::SessionOp(
                SessionOpRequest::ListBackgroundTerminals { .. }
                    | SessionOpRequest::ReadChildTranscript { .. }
                    | SessionOpRequest::ReadSentTurn { .. }
                    | SessionOpRequest::ScanImportableSessions { .. }
                    | SessionOpRequest::GetSessionImportStatus
            )
    )
}

pub(crate) fn jittered_backoff(attempt: u32, seed: u64) -> Duration {
    let shift = attempt.min(9);
    let base_secs = (1_u64 << shift).clamp(1, 300);
    let base_ms = base_secs * 1000;
    let jitter_span = base_ms / 5;
    let offset = (seed % (jitter_span * 2 + 1)) as i64 - jitter_span as i64;
    let final_ms = (base_ms as i64 + offset).clamp(1000, 300_000) as u64;
    Duration::from_millis(final_ms)
}

pub(crate) fn init_jitter_seed() -> u64 {
    let mut bytes = [0_u8; 8];
    if getrandom::fill(&mut bytes).is_ok() {
        u64::from_ne_bytes(bytes)
    } else {
        0x9e37_79b9_7f4a_7c15
    }
}

pub(crate) fn next_jitter_seed(fallback_seed: &mut u64) -> u64 {
    let mut bytes = [0_u8; 8];
    if getrandom::fill(&mut bytes).is_ok() {
        u64::from_ne_bytes(bytes)
    } else {
        *fallback_seed = fallback_seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        *fallback_seed
    }
}
