//! Event-batch coalescing for GPUI runtime broadcasts (`#1414`, `#1386`).
//!
//! Coalesces burst invalidations per `(host_id, kind, resource_key)`, drops earlier
//! coalescable invalidations superseded by a same-host `Resync`, and preserves every
//! non-coalescable user/approval/mutation/terminal event in exact arrival order.

use std::collections::{HashMap, HashSet};

use sage_acp_service::ArtifactChange;
use sage_host_protocol::event::{HostEvent, WireArtifactChange};
use sage_host_protocol::id::HostId;

use super::{BackendEvent, RuntimeEvent};

#[derive(Hash, PartialEq, Eq)]
enum CoalesceKey {
    ConnectionChanged,
    ConnectingStep,
    LocalProjection(String, String),
    LocalArtifacts(String, String, Option<String>),
    LocalWriting(String, String),
    LocalSubthreads(String, String),
    LocalRepo(Option<String>),
    LocalHarnesses,
    LocalCommands,
    LocalMcp,
    LocalPinnedApps,
    LocalQuota,
    LocalOpenRequests,
    LocalResync,
    HostProjection(HostId, String, String),
    HostArtifacts(HostId, String, String, Option<String>),
    HostWriting(HostId, String, String),
    HostSubthreads(HostId, String, String),
    HostRepo(HostId, Option<String>),
    HostHarnesses(HostId),
    HostCommands(HostId),
    HostMcp(HostId),
    HostPinnedApps(HostId),
    HostQuota(HostId),
    HostOpenRequests(HostId),
    HostRemotePorts(HostId),
    HostComputerLoad(HostId),
    HostResync(HostId),
}

fn host_event_key(host: HostId, ev: &HostEvent) -> Option<CoalesceKey> {
    match ev {
        HostEvent::ProjectionChanged {
            project_id,
            chat_id,
            ..
        } => Some(CoalesceKey::HostProjection(
            host,
            project_id.clone(),
            chat_id.clone(),
        )),
        HostEvent::ArtifactsChanged {
            project_id,
            chat_id,
            artifact_id,
        } => Some(CoalesceKey::HostArtifacts(
            host,
            project_id.clone(),
            chat_id.clone(),
            artifact_id.clone(),
        )),
        HostEvent::ArtifactsNotice(notice) => match &notice.change {
            WireArtifactChange::Writing { artifact } => Some(CoalesceKey::HostWriting(
                host,
                notice.chat_id.clone(),
                artifact.tool_call_id.clone(),
            )),
            WireArtifactChange::Saved { .. } | WireArtifactChange::Refused => None,
        },
        HostEvent::SubthreadsChanged {
            project_id,
            parent_chat_id,
        } => Some(CoalesceKey::HostSubthreads(
            host,
            project_id.clone(),
            parent_chat_id.clone(),
        )),
        HostEvent::RepoStateChanged { project_id } => {
            Some(CoalesceKey::HostRepo(host, project_id.clone()))
        }
        HostEvent::HarnessesUpdated => Some(CoalesceKey::HostHarnesses(host)),
        HostEvent::CommandsChanged => Some(CoalesceKey::HostCommands(host)),
        HostEvent::McpServersChanged => Some(CoalesceKey::HostMcp(host)),
        HostEvent::PinnedAppsChanged => Some(CoalesceKey::HostPinnedApps(host)),
        HostEvent::QuotaUpdated(_) => Some(CoalesceKey::HostQuota(host)),
        HostEvent::OpenRequestsChanged => Some(CoalesceKey::HostOpenRequests(host)),
        HostEvent::RemotePortsChanged { .. } => Some(CoalesceKey::HostRemotePorts(host)),
        HostEvent::ComputerLoad { .. } => Some(CoalesceKey::HostComputerLoad(host)),
        HostEvent::Resync => Some(CoalesceKey::HostResync(host)),
        _ => None,
    }
}

fn backend_event_key(ev: &BackendEvent) -> Option<CoalesceKey> {
    match ev {
        BackendEvent::ProjectionChanged {
            project_id,
            chat_id,
        } => Some(CoalesceKey::LocalProjection(
            project_id.clone(),
            chat_id.clone(),
        )),
        BackendEvent::ArtifactsChanged {
            project_id,
            chat_id,
            artifact_id,
        } => Some(CoalesceKey::LocalArtifacts(
            project_id.clone(),
            chat_id.clone(),
            artifact_id.clone(),
        )),
        BackendEvent::ArtifactsNotice(notice) => match &notice.change {
            ArtifactChange::Writing(artifact) => Some(CoalesceKey::LocalWriting(
                notice.chat_id.clone(),
                artifact.tool_call_id.clone(),
            )),
            ArtifactChange::Saved { .. } | ArtifactChange::Refused => None,
        },
        BackendEvent::SubthreadsChanged {
            project_id,
            parent_chat_id,
        } => Some(CoalesceKey::LocalSubthreads(
            project_id.clone(),
            parent_chat_id.clone(),
        )),
        BackendEvent::RepoStateChanged { project_id } => {
            Some(CoalesceKey::LocalRepo(project_id.clone()))
        }
        BackendEvent::HarnessesUpdated => Some(CoalesceKey::LocalHarnesses),
        BackendEvent::CommandsChanged => Some(CoalesceKey::LocalCommands),
        BackendEvent::McpServersChanged => Some(CoalesceKey::LocalMcp),
        BackendEvent::PinnedAppsChanged => Some(CoalesceKey::LocalPinnedApps),
        BackendEvent::QuotaUpdated(_) => Some(CoalesceKey::LocalQuota),
        BackendEvent::OpenRequestsChanged => Some(CoalesceKey::LocalOpenRequests),
        BackendEvent::Resync => Some(CoalesceKey::LocalResync),
        _ => None,
    }
}

fn event_key(ev: &RuntimeEvent) -> Option<CoalesceKey> {
    match ev {
        RuntimeEvent::ConnectionChanged => Some(CoalesceKey::ConnectionChanged),
        RuntimeEvent::ConnectingStep => Some(CoalesceKey::ConnectingStep),
        RuntimeEvent::Host(env) => host_event_key(env.host_id, &env.event),
        RuntimeEvent::Local(ev) => backend_event_key(ev),
        RuntimeEvent::SignInQuestionsChanged => None,
    }
}

fn superseded_by_host_resync(ev: &HostEvent) -> bool {
    matches!(
        ev,
        HostEvent::ProjectionChanged { .. }
            | HostEvent::ChatStreamDelta(_)
            | HostEvent::ArtifactsChanged { .. }
            | HostEvent::SubthreadsChanged { .. }
            | HostEvent::RepoStateChanged { .. }
            | HostEvent::HarnessesUpdated
            | HostEvent::CommandsChanged
            | HostEvent::McpServersChanged
            | HostEvent::PinnedAppsChanged
            | HostEvent::QuotaUpdated(_)
            | HostEvent::RemotePortsChanged { .. }
            | HostEvent::ComputerLoad { .. }
    )
}

fn superseded_by_local_resync(ev: &BackendEvent) -> bool {
    matches!(
        ev,
        BackendEvent::ProjectionChanged { .. }
            | BackendEvent::ArtifactsChanged { .. }
            | BackendEvent::SubthreadsChanged { .. }
            | BackendEvent::RepoStateChanged { .. }
            | BackendEvent::HarnessesUpdated
            | BackendEvent::CommandsChanged
            | BackendEvent::McpServersChanged
            | BackendEvent::PinnedAppsChanged
            | BackendEvent::QuotaUpdated(_)
    )
}

type StreamDeltaKey = (HostId, String, String, String);

/// Coalesces bursty refresh/invalidation events in a batch while preserving ordering and
/// retaining every non-coalescable user/approval/mutation/terminal event (`#1414`).
pub fn coalesce_runtime_events(events: Vec<RuntimeEvent>) -> Vec<RuntimeEvent> {
    if events.len() <= 1 {
        return events;
    }
    let mut last_idx: HashMap<CoalesceKey, usize> = HashMap::with_capacity(events.len());
    let mut last_host_resync: HashMap<HostId, usize> = HashMap::new();
    let mut last_local_resync: Option<usize> = None;

    for (idx, ev) in events.iter().enumerate() {
        if let Some(key) = event_key(ev) {
            last_idx.insert(key, idx);
        }
        match ev {
            RuntimeEvent::Host(env) if matches!(env.event, HostEvent::Resync) => {
                last_host_resync.insert(env.host_id, idx);
            }
            RuntimeEvent::Local(BackendEvent::Resync) => {
                last_local_resync = Some(idx);
            }
            _ => {}
        }
    }

    let mut proj_needs_full: HashSet<(HostId, String, String)> = HashSet::new();
    let mut last_delta_idx: HashMap<StreamDeltaKey, usize> = HashMap::new();
    let mut out: Vec<RuntimeEvent> = Vec::with_capacity(events.len());
    for (idx, mut ev) in events.into_iter().enumerate() {
        let superseded = match &ev {
            RuntimeEvent::Host(env) => last_host_resync
                .get(&env.host_id)
                .is_some_and(|&r_idx| idx < r_idx && superseded_by_host_resync(&env.event)),
            RuntimeEvent::Local(bev) => last_local_resync
                .is_some_and(|r_idx| idx < r_idx && superseded_by_local_resync(bev)),
            _ => false,
        };
        if superseded {
            continue;
        }
        if let RuntimeEvent::Host(ref env) = ev
            && let HostEvent::ProjectionChanged {
                ref project_id,
                ref chat_id,
                text_delta_only: false,
                ..
            } = env.event
        {
            proj_needs_full.insert((env.host_id, project_id.clone(), chat_id.clone()));
        }
        if let Some(key) = event_key(&ev)
            && last_idx.get(&key).copied() != Some(idx)
        {
            continue;
        }
        if let RuntimeEvent::Host(env) = &mut ev {
            match &mut env.event {
                HostEvent::ChatStreamDelta(delta) => {
                    let key = (
                        env.host_id,
                        delta.chat_id.clone(),
                        delta.turn_id.clone(),
                        delta.item_id.clone(),
                    );
                    if let Some(&prev_idx) = last_delta_idx.get(&key)
                        && let Some(RuntimeEvent::Host(prev_env)) = out.get_mut(prev_idx)
                        && let HostEvent::ChatStreamDelta(ref mut prev_delta) = prev_env.event
                        && prev_delta.try_merge(delta)
                    {
                        continue;
                    }
                    last_delta_idx.insert(key, out.len());
                }
                HostEvent::ProjectionChanged {
                    project_id,
                    chat_id,
                    text_delta_only,
                    ..
                } => {
                    if *text_delta_only
                        && proj_needs_full.contains(&(
                            env.host_id,
                            project_id.clone(),
                            chat_id.clone(),
                        ))
                    {
                        *text_delta_only = false;
                    }
                    last_delta_idx.retain(|(h, c, _, _), _| {
                        *h != env.host_id || c.as_str() != chat_id.as_str()
                    });
                }
                HostEvent::Resync => {
                    last_delta_idx.retain(|(h, _, _, _), _| *h != env.host_id);
                }
                _ => {}
            }
        }
        out.push(ev);
    }
    out
}

pub fn coalesce_backend_events(events: Vec<BackendEvent>) -> Vec<BackendEvent> {
    let wrapped = events.into_iter().map(RuntimeEvent::Local).collect();
    coalesce_runtime_events(wrapped)
        .into_iter()
        .filter_map(|ev| match ev {
            RuntimeEvent::Local(b) => Some(b),
            _ => None,
        })
        .collect()
}

pub(crate) fn wire_to_artifacts_notice(
    wire: sage_host_protocol::event::WireArtifactsNotice,
) -> sage_acp_service::ArtifactsNotice {
    let change = match wire.change {
        WireArtifactChange::Writing { artifact } => {
            ArtifactChange::Writing(sage_acp_core::UnsavedArtifact {
                tool_call_id: artifact.tool_call_id,
                artifact_id: artifact.artifact_id,
                title: artifact.title,
                kind: artifact
                    .kind
                    .as_deref()
                    .and_then(|k| sage_core::artifacts::ArtifactKind::parse(k).ok()),
                language: artifact.language,
                content: artifact.content,
                open: artifact.open,
                is_patch: artifact.is_patch,
            })
        }
        WireArtifactChange::Saved {
            artifact_id,
            version,
        } => ArtifactChange::Saved {
            artifact_id,
            version,
        },
        WireArtifactChange::Refused => ArtifactChange::Refused,
    };
    sage_acp_service::ArtifactsNotice {
        project_id: wire.project_id,
        chat_id: wire.chat_id,
        change,
    }
}
