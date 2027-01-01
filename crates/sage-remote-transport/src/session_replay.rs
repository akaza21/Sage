//! Monotonic event sequence validation without rollback and clean-replay coalescing (`#1414`).

use sage_host_protocol::event::{HostEvent, SequencedHostEvent};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResyncReason {
    LogChanged,
    ReplayUnavailable,
    LogMismatch,
    SequenceGap { expected: u64, got: u64 },
    HostRequestedResync,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconnectReplayStatus {
    Initial,
    CleanReplay {
        resumed_from_seq: u64,
        target_seq: u64,
    },
    GapResync {
        reason: ResyncReason,
    },
}

impl ReconnectReplayStatus {
    pub const fn needs_resync(self) -> bool {
        matches!(self, Self::GapResync { .. })
    }

    pub const fn is_clean_replay(self) -> bool {
        matches!(self, Self::CleanReplay { .. })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReplayStats {
    pub duplicate_events_dropped: u64,
    pub coalesced_events_dropped: u64,
    pub resyncs_emitted: u64,
    pub clean_replays: u64,
}

#[derive(Debug, PartialEq, Eq)]
enum CoalesceKey {
    ProjectionChanged(String, String),
    ArtifactsChanged(String, String, Option<String>),
    SubthreadsChanged(String, String),
    RepoStateChanged(Option<String>),
    HarnessesUpdated,
    CommandsChanged,
    McpServersChanged,
    PinnedAppsChanged,
    RemotePortsChanged,
    ComputerLoad,
}

fn coalesce_key(event: &HostEvent) -> Option<CoalesceKey> {
    match event {
        HostEvent::ProjectionChanged {
            project_id,
            chat_id,
            ..
        } => Some(CoalesceKey::ProjectionChanged(
            project_id.clone(),
            chat_id.clone(),
        )),
        HostEvent::ArtifactsChanged {
            project_id,
            chat_id,
            artifact_id,
        } => Some(CoalesceKey::ArtifactsChanged(
            project_id.clone(),
            chat_id.clone(),
            artifact_id.clone(),
        )),
        HostEvent::SubthreadsChanged {
            project_id,
            parent_chat_id,
        } => Some(CoalesceKey::SubthreadsChanged(
            project_id.clone(),
            parent_chat_id.clone(),
        )),
        HostEvent::RepoStateChanged { project_id } => {
            Some(CoalesceKey::RepoStateChanged(project_id.clone()))
        }
        HostEvent::HarnessesUpdated => Some(CoalesceKey::HarnessesUpdated),
        HostEvent::CommandsChanged => Some(CoalesceKey::CommandsChanged),
        HostEvent::McpServersChanged => Some(CoalesceKey::McpServersChanged),
        HostEvent::PinnedAppsChanged => Some(CoalesceKey::PinnedAppsChanged),
        HostEvent::RemotePortsChanged { .. } => Some(CoalesceKey::RemotePortsChanged),
        HostEvent::ComputerLoad { .. } => Some(CoalesceKey::ComputerLoad),
        HostEvent::ChatStreamDelta(_)
        | HostEvent::OpenRequestsChanged
        | HostEvent::ArtifactsNotice(_)
        | HostEvent::HarnessRefreshFinished { .. }
        | HostEvent::HarnessModelsReady { .. }
        | HostEvent::CloneProgress { .. }
        | HostEvent::SessionImportProgress(_)
        | HostEvent::HarnessInstallProgress(_)
        | HostEvent::QuotaUpdated(_)
        | HostEvent::QuotaProbeFinished { .. }
        | HostEvent::SteerAccepted { .. }
        | HostEvent::SteerFallback { .. }
        | HostEvent::SendFailed { .. }
        | HostEvent::Toast { .. }
        | HostEvent::Resync
        | HostEvent::OpenExternalUrl { .. }
        | HostEvent::TerminalEnded { .. }
        | HostEvent::BrowserMcpCommand { .. }
        | HostEvent::BrowserTabLifecycle { .. }
        | HostEvent::HostShuttingDown { .. } => None,
    }
}

pub struct ReplayTracker {
    has_connected_once: bool,
    event_log_id: Option<Uuid>,
    last_event_seq: u64,
    replay_target_seq: Option<u64>,
    pending_coalesced: Vec<(CoalesceKey, SequencedHostEvent)>,
    status: ReconnectReplayStatus,
    stats: ReplayStats,
}

impl Default for ReplayTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl ReplayTracker {
    pub const fn new() -> Self {
        Self {
            has_connected_once: false,
            event_log_id: None,
            last_event_seq: 0,
            replay_target_seq: None,
            pending_coalesced: Vec::new(),
            status: ReconnectReplayStatus::Initial,
            stats: ReplayStats {
                duplicate_events_dropped: 0,
                coalesced_events_dropped: 0,
                resyncs_emitted: 0,
                clean_replays: 0,
            },
        }
    }

    pub fn hello_resume_cursor(&self) -> (Option<Uuid>, u64) {
        (self.event_log_id, self.last_event_seq)
    }

    pub fn last_event_seq(&self) -> u64 {
        self.last_event_seq
    }

    pub fn event_log_id(&self) -> Option<Uuid> {
        self.event_log_id
    }

    pub fn status(&self) -> ReconnectReplayStatus {
        self.status
    }

    pub fn stats(&self) -> ReplayStats {
        self.stats
    }

    /// Processes a completed `HelloAck` and returns `(status, emit_resync)`.
    pub fn on_handshake(
        &mut self,
        event_log_id: Uuid,
        resume_event_seq: u64,
        replay_available: bool,
    ) -> (ReconnectReplayStatus, bool) {
        self.pending_coalesced.clear();
        self.replay_target_seq = None;

        if !self.has_connected_once {
            self.has_connected_once = true;
            self.event_log_id = Some(event_log_id);
            self.last_event_seq = resume_event_seq;
            self.status = if replay_available {
                ReconnectReplayStatus::Initial
            } else {
                self.stats.resyncs_emitted = self.stats.resyncs_emitted.saturating_add(1);
                ReconnectReplayStatus::GapResync {
                    reason: ResyncReason::ReplayUnavailable,
                }
            };
            return (self.status, !replay_available);
        }

        let same_log = self.event_log_id == Some(event_log_id);
        let prev_seq = self.last_event_seq;
        if same_log && replay_available && resume_event_seq >= prev_seq {
            if resume_event_seq > prev_seq {
                self.replay_target_seq = Some(resume_event_seq);
            }
            self.status = ReconnectReplayStatus::CleanReplay {
                resumed_from_seq: prev_seq,
                target_seq: resume_event_seq,
            };
            self.stats.clean_replays = self.stats.clean_replays.saturating_add(1);
            return (self.status, false);
        }

        let reason = if !same_log {
            ResyncReason::LogChanged
        } else {
            ResyncReason::ReplayUnavailable
        };
        self.event_log_id = Some(event_log_id);
        self.last_event_seq = resume_event_seq;
        self.status = ReconnectReplayStatus::GapResync { reason };
        self.stats.resyncs_emitted = self.stats.resyncs_emitted.saturating_add(1);
        (self.status, true)
    }

    /// Validates an inbound `WireFrame::Event` monotonically without rollback and returns
    /// ordered events to emit (deduplicating coalescable invalidations during contiguous replay).
    pub fn on_event(
        &mut self,
        event_log_id: Uuid,
        seq: u64,
        event: HostEvent,
    ) -> Vec<SequencedHostEvent> {
        let mut out = Vec::new();
        if let Some(expected_log) = self.event_log_id
            && expected_log != event_log_id
        {
            self.pending_coalesced.clear();
            self.replay_target_seq = None;
            self.event_log_id = Some(event_log_id);
            self.last_event_seq = seq;
            self.status = ReconnectReplayStatus::GapResync {
                reason: ResyncReason::LogMismatch,
            };
            self.stats.resyncs_emitted = self.stats.resyncs_emitted.saturating_add(1);
            out.push(SequencedHostEvent {
                event_log_id,
                seq,
                event: HostEvent::Resync,
            });
            if !matches!(event, HostEvent::Resync) {
                out.push(SequencedHostEvent {
                    event_log_id,
                    seq,
                    event,
                });
            }
            return out;
        }
        if self.event_log_id.is_none() {
            self.event_log_id = Some(event_log_id);
        }

        if seq > 0 {
            let prev = self.last_event_seq;
            if seq <= prev {
                self.stats.duplicate_events_dropped =
                    self.stats.duplicate_events_dropped.saturating_add(1);
                return out;
            }
            if prev > 0 && seq > prev + 1 {
                self.pending_coalesced.clear();
                self.replay_target_seq = None;
                self.last_event_seq = seq;
                self.status = ReconnectReplayStatus::GapResync {
                    reason: ResyncReason::SequenceGap {
                        expected: prev + 1,
                        got: seq,
                    },
                };
                self.stats.resyncs_emitted = self.stats.resyncs_emitted.saturating_add(1);
                out.push(SequencedHostEvent {
                    event_log_id,
                    seq,
                    event: HostEvent::Resync,
                });
                if !matches!(event, HostEvent::Resync) {
                    out.push(SequencedHostEvent {
                        event_log_id,
                        seq,
                        event,
                    });
                }
                return out;
            }
            self.last_event_seq = seq;
        }

        if matches!(event, HostEvent::Resync) {
            self.pending_coalesced.clear();
            self.replay_target_seq = None;
            self.status = ReconnectReplayStatus::GapResync {
                reason: ResyncReason::HostRequestedResync,
            };
            self.stats.resyncs_emitted = self.stats.resyncs_emitted.saturating_add(1);
            out.push(SequencedHostEvent {
                event_log_id,
                seq,
                event,
            });
            return out;
        }

        let seq_event = SequencedHostEvent {
            event_log_id,
            seq,
            event,
        };
        if let Some(target) = self.replay_target_seq {
            if let Some(key) = coalesce_key(&seq_event.event) {
                if let Some(pos) = self.pending_coalesced.iter().position(|(k, _)| *k == key) {
                    self.pending_coalesced.remove(pos);
                    self.stats.coalesced_events_dropped =
                        self.stats.coalesced_events_dropped.saturating_add(1);
                }
                self.pending_coalesced.push((key, seq_event));
                if seq >= target {
                    self.replay_target_seq = None;
                    out.extend(self.pending_coalesced.drain(..).map(|(_, ev)| ev));
                }
                return out;
            }
            // Non-coalescable events deliver immediately without waiting for replay burst end.
            if seq >= target {
                self.replay_target_seq = None;
                out.extend(self.pending_coalesced.drain(..).map(|(_, ev)| ev));
            }
            out.push(seq_event);
            return out;
        }

        out.push(seq_event);
        out
    }

    /// Flushes any buffered replay invalidations (for example on disconnect or stream idle).
    pub fn flush_pending(&mut self) -> Vec<SequencedHostEvent> {
        self.replay_target_seq = None;
        self.pending_coalesced.drain(..).map(|(_, ev)| ev).collect()
    }
}
