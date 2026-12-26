use sage_host_protocol::event::{HostEvent, HostEventEnvelope};

use super::{BackendEvent, RuntimeEvent};

pub fn coalesce_runtime_events(events: Vec<RuntimeEvent>) -> Vec<RuntimeEvent> {
    let mut out = Vec::with_capacity(events.len());
    for ev in events {
        match ev {
            RuntimeEvent::Host(env) => {
                let keep = match &env.event {
                    HostEvent::ProjectionChanged {
                        project_id,
                        chat_id,
                    } => !out.iter().any(|seen| {
                        matches!(
                            seen,
                            RuntimeEvent::Host(HostEventEnvelope {
                                host_id,
                                event: HostEvent::ProjectionChanged { project_id: p, chat_id: c },
                            }) if *host_id == env.host_id && p == project_id && c == chat_id
                        )
                    }),
                    HostEvent::ArtifactsChanged {
                        project_id,
                        chat_id,
                    } => !out.iter().any(|seen| {
                        matches!(
                            seen,
                            RuntimeEvent::Host(HostEventEnvelope {
                                host_id,
                                event: HostEvent::ArtifactsChanged { project_id: p, chat_id: c },
                            }) if *host_id == env.host_id && p == project_id && c == chat_id
                        )
                    }),
                    HostEvent::SubthreadsChanged {
                        project_id,
                        parent_chat_id,
                    } => !out.iter().any(|seen| {
                        matches!(
                            seen,
                            RuntimeEvent::Host(HostEventEnvelope {
                                host_id,
                                event: HostEvent::SubthreadsChanged { project_id: p, parent_chat_id: c },
                            }) if *host_id == env.host_id && p == project_id && c == parent_chat_id
                        )
                    }),
                    HostEvent::Resync => !out.iter().any(|seen| {
                        matches!(
                            seen,
                            RuntimeEvent::Host(HostEventEnvelope {
                                host_id,
                                event: HostEvent::Resync,
                            }) if *host_id == env.host_id
                        )
                    }),
                    HostEvent::HarnessesUpdated => !out.iter().any(|seen| {
                        matches!(
                            seen,
                            RuntimeEvent::Host(HostEventEnvelope {
                                host_id,
                                event: HostEvent::HarnessesUpdated,
                            }) if *host_id == env.host_id
                        )
                    }),
                    HostEvent::HarnessModelsReady { harness_id, .. } => {
                        out.retain(|seen| {
                            !matches!(
                                seen,
                                RuntimeEvent::Host(HostEventEnvelope {
                                    host_id,
                                    event: HostEvent::HarnessModelsReady { harness_id: h, .. },
                                }) if *host_id == env.host_id && h == harness_id
                            )
                        });
                        true
                    }
                    HostEvent::CommandsChanged => !out.iter().any(|seen| {
                        matches!(
                            seen,
                            RuntimeEvent::Host(HostEventEnvelope {
                                host_id,
                                event: HostEvent::CommandsChanged,
                            }) if *host_id == env.host_id
                        )
                    }),
                    HostEvent::PinnedAppsChanged => !out.iter().any(|seen| {
                        matches!(
                            seen,
                            RuntimeEvent::Host(HostEventEnvelope {
                                host_id,
                                event: HostEvent::PinnedAppsChanged,
                            }) if *host_id == env.host_id
                        )
                    }),
                    HostEvent::QuotaUpdated(_) => {
                        out.retain(|seen| {
                            !matches!(
                                seen,
                                RuntimeEvent::Host(HostEventEnvelope {
                                    host_id,
                                    event: HostEvent::QuotaUpdated(_),
                                }) if *host_id == env.host_id
                            )
                        });
                        true
                    }
                    HostEvent::RepoStateChanged { project_id } => !out.iter().any(|seen| {
                        matches!(
                            seen,
                            RuntimeEvent::Host(HostEventEnvelope {
                                host_id,
                                event: HostEvent::RepoStateChanged { project_id: p },
                            }) if *host_id == env.host_id && p == project_id
                        )
                    }),
                    HostEvent::RemotePortsChanged { .. } => {
                        out.retain(|seen| {
                            !matches!(
                                seen,
                                RuntimeEvent::Host(HostEventEnvelope {
                                    host_id,
                                    event: HostEvent::RemotePortsChanged { .. },
                                }) if *host_id == env.host_id
                            )
                        });
                        true
                    }
                    HostEvent::OpenRequestsChanged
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
                    | HostEvent::HostShuttingDown { .. } => true,
                };
                if keep {
                    out.push(RuntimeEvent::Host(env));
                }
            }
            RuntimeEvent::Local(ev) => {
                let keep = match &ev {
                    BackendEvent::VoiceProgress(_) => {
                        out.retain(|seen| {
                            !matches!(seen, RuntimeEvent::Local(BackendEvent::VoiceProgress(_)))
                        });
                        true
                    }
                    BackendEvent::PinnedAppsChanged => !out.iter().any(|seen| {
                        matches!(seen, RuntimeEvent::Local(BackendEvent::PinnedAppsChanged))
                    }),
                    BackendEvent::Resync => !out
                        .iter()
                        .any(|seen| matches!(seen, RuntimeEvent::Local(BackendEvent::Resync))),
                    _ => true,
                };
                if keep {
                    out.push(RuntimeEvent::Local(ev));
                }
            }
        }
    }
    out
}

pub fn coalesce_backend_events(events: Vec<BackendEvent>) -> Vec<BackendEvent> {
    let mut out = Vec::with_capacity(events.len());
    for event in events {
        let keep = match &event {
            BackendEvent::ProjectionChanged {
                project_id,
                chat_id,
            } => !out.iter().any(|seen| {
                matches!(
                    seen,
                    BackendEvent::ProjectionChanged {
                        project_id: p,
                        chat_id: c
                    } if p == project_id && c == chat_id
                )
            }),
            BackendEvent::ArtifactsChanged {
                project_id,
                chat_id,
            } => !out.iter().any(|seen| {
                matches!(
                    seen,
                    BackendEvent::ArtifactsChanged {
                        project_id: p,
                        chat_id: c
                    } if p == project_id && c == chat_id
                )
            }),
            BackendEvent::SubthreadsChanged {
                project_id,
                parent_chat_id,
            } => !out.iter().any(|seen| {
                matches!(
                    seen,
                    BackendEvent::SubthreadsChanged {
                        project_id: p,
                        parent_chat_id: c
                    } if p == project_id && c == parent_chat_id
                )
            }),
            BackendEvent::Resync => {
                !out.iter().any(|seen| matches!(seen, BackendEvent::Resync))
            }
            BackendEvent::HarnessesUpdated => !out
                .iter()
                .any(|seen| matches!(seen, BackendEvent::HarnessesUpdated)),
            BackendEvent::HarnessModelsReady { harness_id, .. } => {
                out.retain(|seen| {
                    !matches!(
                        seen,
                        BackendEvent::HarnessModelsReady { harness_id: h, .. } if h == harness_id
                    )
                });
                true
            }
            BackendEvent::CommandsChanged => !out
                .iter()
                .any(|seen| matches!(seen, BackendEvent::CommandsChanged)),
            BackendEvent::PinnedAppsChanged => !out
                .iter()
                .any(|seen| matches!(seen, BackendEvent::PinnedAppsChanged)),
            BackendEvent::QuotaUpdated(_) => {
                out.retain(|seen| !matches!(seen, BackendEvent::QuotaUpdated(_)));
                true
            }
            BackendEvent::VoiceProgress(_) => {
                out.retain(|seen| !matches!(seen, BackendEvent::VoiceProgress(_)));
                true
            }
            BackendEvent::RepoStateChanged { project_id } => !out.iter().any(|seen| {
                matches!(seen, BackendEvent::RepoStateChanged { project_id: p } if p == project_id)
            }),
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
            out.push(event);
        }
    }
    out
}
