mod abandoned;
mod action_handoff;
pub(crate) mod always;
mod background_terminals;
pub(crate) mod capabilities;
mod fork;
pub(crate) use fork::fork_reply;
pub(crate) mod command_explore;
pub(crate) mod command_output_stream;
mod command_snapshots;
mod compactions;
mod construction;
mod errors;
mod goal;
mod hook_runs;
mod mcp;
pub(crate) use mcp::{McpListAnswer, unbounded_mcp_list};
mod mcp_tools;
mod native_read;
mod notices;
mod permissions;
pub(crate) use permissions::{
    ASYNC_USER_INPUT_TOOL, ELICITATION_METHOD, PermissionRequest, USER_INPUT_METHOD,
};
mod provisional;
mod rate_limits;
mod revert;

const REJECTED_TURN: &str = "rejected-";
mod session;
mod skills;
mod threads;
mod turn_prompt;
mod turn_spend;
mod turn_starts;
mod turns;

pub use errors::{AdapterError, IngressError};
pub(crate) use errors::{TurnStartedRejection, ingress_error_note};

use command_snapshots::CommandItemSnapshots;
pub(crate) use command_snapshots::CommandSnapshot;
pub(crate) use notices::WarningKind;
use turn_starts::{StartState, TurnStarts};

use sage_acp_protocol::{
    contract::{BoundedVec, RequiredText, RuntimeEpoch, SafeText, SageAgentSessionId},
    intent::{
        CapabilitySnapshotV1, ExternalId, MAX_PLAN_ENTRIES, NormalizedPlanEntry,
        session_event::{SessionActivity, SessionScopedEvent},
    },
    lifecycle::TurnState,
};
use sage_core::limits::LIMITS;

use super::{
    incoming::{IngressDisposition, ResourceMapper, ingest},
    manifest::{CuratedCapabilityCeiling, Platform},
    request::{OutgoingRequest, RequestKind},
};

pub(crate) type PlanEntries = BoundedVec<NormalizedPlanEntry, MAX_PLAN_ENTRIES>;
type ClientMessageId = RequiredText<512>;

fn push_bounded<T>(rows: &mut Vec<T>, maximum: usize, row: T) {
    if rows.len() >= maximum {
        rows.remove(0);
    }
    rows.push(row);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalKind {
    Session,
    Turn,
    Item,
    Request,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedExternalId {
    pub binding_digest: [u8; 32],
    pub runtime_epoch: RuntimeEpoch,
    pub session_id: SageAgentSessionId,
    pub turn_id: Option<ExternalId>,
    pub turn_client_message_id: Option<RequiredText<512>>,
    pub kind: ExternalKind,
    pub external_id: ExternalId,
}

#[derive(Debug, Clone, PartialEq)]
struct NegotiatedMethods {
    snapshot: CapabilitySnapshotV1,
    models: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TurnBinding {
    NewlyActive,
    Active,
    PreviousTerminal,
    Provisional,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FilesToApprove {
    pub(crate) names: String,
    pub(crate) shown_changes: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TurnStartFailure {
    Failed(ScopedExternalId),
    Late,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PermissionRegistration {
    New(ScopedExternalId),
    DuplicatePending,
    DuplicateCommitted(Vec<u8>),
    CapExceeded,
}

#[derive(Clone, PartialEq)]
pub struct CodexAdapter {
    binding_digest: [u8; 32],
    runtime_epoch: RuntimeEpoch,
    session_id: SageAgentSessionId,
    platform: Platform,
    codex_home: String,
    runtime_version: String,
    capability_ceiling: CuratedCapabilityCeiling,
    observed_build_characterisation: Option<sage_domain::harness::HarnessCharacterisation>,
    pending: Vec<(u64, RequestKind)>,
    negotiated: Option<NegotiatedMethods>,
    external_thread_id: Option<ExternalId>,
    browser_mcp_failure_reported: bool,
    pending_browser_mcp_failure_threads: Vec<String>,
    pending_session_notices: Vec<SessionScopedEvent>,
    refuses_edits: bool,
    said_edits_are_refused: bool,
    files_awaiting_approval: Vec<((String, String), FilesToApprove)>,
    recent_warnings: Vec<(WarningKind, String)>,
    turn_starts: TurnStarts,
    provisional_turn: Option<provisional::ProvisionalTurn>,
    action_handoff: Option<action_handoff::ActionHandoff>,
    native_turn: action_handoff::NativeTurn,
    deferred_interrupt: bool,
    active_turn: Option<turns::TurnRecord>,
    previous_turn: Option<turns::TurnRecord>,
    older_turns: Vec<ExternalId>,
    command_item_snapshots: CommandItemSnapshots,
    running_mcp_tools: Vec<mcp_tools::RunningMcpTool>,
    running_hooks: Vec<SessionActivity>,
    compactions: compactions::Compactions,
    subagent_labels: Vec<(SafeText<512>, SafeText<512>)>,
    child_threads: Vec<SafeText<512>>,
    bound_child_threads: Vec<SafeText<512>>,
    unknown_child_notification_reported: bool,
    permission_requests: Vec<PermissionRequest>,
    goal: goal::Goal,
    pending_read: Option<(u64, sage_acp_core::NativeRead)>,
    child_read_tombstone: Option<u64>,
    abandoned: Vec<(u64, RequestKind)>,
    rate_limits_blocked: bool,
    native_root: Option<super::request::NativeProjectRoot>,
    listed_sessions: Vec<String>,
    mcp_refresh_queued: bool,
    mcp_revision: u64,
    skills: skills::Skills,
    pending_fork: Option<u64>,
    forks: fork::ForkLedger,
    revert_target: Option<String>,
    reverted_turn: Option<String>,
    usage_high_water: turn_spend::TokenCounts,
    turn_spend: (String, turn_spend::TokenCounts),
}

impl CodexAdapter {
    pub(crate) fn has_active_turn(&self) -> bool {
        self.active_turn.is_some()
    }

    pub(crate) fn root_names_turn(&self, root: &str) -> bool {
        match &self.active_turn {
            Some(active) => active.id.as_str() == root,
            None => {
                let mut starts = self.pending.iter().filter(|(_, kind)| kind.starts_turn());
                matches!(
                    (starts.next(), starts.next()),
                    (Some((_, RequestKind::Review)), None)
                )
            }
        }
    }

    pub(crate) fn has_bound_thread(&self) -> bool {
        self.external_thread_id.is_some()
    }

    pub(crate) fn effective_capabilities(&self) -> Result<CapabilitySnapshotV1, AdapterError> {
        self.negotiated
            .as_ref()
            .map(|value| value.snapshot.clone())
            .ok_or(AdapterError::CapabilityUnavailable)
    }

    pub fn runtime_epoch(&self) -> RuntimeEpoch {
        self.runtime_epoch
    }

    pub fn session_id(&self) -> &SageAgentSessionId {
        &self.session_id
    }

    pub fn reject_before_write(&mut self, id: u64) -> Result<(), AdapterError> {
        match self.pending_kind(id).ok_or(AdapterError::ForeignRequest)? {
            kind if kind.starts_turn() => {
                self.turn_starts.discard_pending(id)?;
                self.deferred_interrupt = false;
            }
            kind if kind.is_native_read() => self.pending_read = None,
            RequestKind::GoalGet => self.goal_get_failed(id),
            RequestKind::GoalPause | RequestKind::GoalClear => self.goal.mutation_fence = None,
            RequestKind::SkillsList => self.skills_unsent(),
            RequestKind::Fork => self.pending_fork = None,
            _ => {}
        }
        self.forks.release_unwritten(id);
        if self.take_pending(id) == Some(RequestKind::Interrupt) {
            let still_stopping = self.awaits(RequestKind::Interrupt);
            if let Some(active) = &mut self.active_turn {
                active.user_stop = still_stopping;
            }
        }
        Ok(())
    }

    pub(crate) fn pending_kind(&self, id: u64) -> Option<RequestKind> {
        self.pending
            .iter()
            .find_map(|(pending, kind)| (*pending == id).then_some(*kind))
    }

    pub fn ingest<M: ResourceMapper + ?Sized>(
        &mut self,
        bytes: &[u8],
        mapper: &M,
    ) -> Result<IngressDisposition, AdapterError> {
        self.ingest_with_declarations(bytes, mapper, &Default::default())
    }

    pub(crate) fn ingest_with_declarations<M: ResourceMapper + ?Sized>(
        &mut self,
        bytes: &[u8],
        mapper: &M,
        declarations: &sage_acp_protocol::declared_test::DeclaredTestCommands,
    ) -> Result<IngressDisposition, AdapterError> {
        ingest(self, bytes, mapper, declarations).map_err(AdapterError::Ingress)
    }

    pub(super) fn take_pending(&mut self, id: u64) -> Option<RequestKind> {
        let index = (self.pending.iter()).position(|(pending, _)| *pending == id)?;
        Some(self.pending.swap_remove(index).1)
    }

    pub(super) fn fail_turn_start(&mut self, id: u64) -> Result<TurnStartFailure, AdapterError> {
        if !self.pending_kind(id).is_some_and(RequestKind::starts_turn) {
            return Err(AdapterError::TurnIntentConflict);
        }
        let result = self.fail_start(id)?;
        self.finish_turn_start_response(id)?;
        Ok(result)
    }

    fn fail_start(&mut self, id: u64) -> Result<TurnStartFailure, AdapterError> {
        let start = self.turn_starts.find(id)?;
        match start.state {
            StartState::Pending => {
                let turn = ExternalId::new("externalTurnId", format!("{REJECTED_TURN}{id}"))?;
                self.begin_turn(turn, start.client_message_id);
            }
            StartState::Active(turn) if self.is_active_turn(turn.as_str()) => {}
            StartState::Active(_) => return Err(AdapterError::TurnIntentConflict),
            StartState::Terminal(_) => return Ok(TurnStartFailure::Late),
        }
        self.fail_active_turn().map(TurnStartFailure::Failed)
    }

    pub(super) fn fail_pending_turn_start(&mut self) -> Result<TurnStartFailure, AdapterError> {
        let mut turn_starts = self
            .pending
            .iter()
            .filter_map(|(id, kind)| kind.starts_turn().then_some(*id));
        match (turn_starts.next(), turn_starts.next()) {
            (Some(id), None) => self.fail_turn_start(id),
            (None, None) if self.action_handoff.is_some() => self.fail_action_handoff(),
            _ => Err(AdapterError::TurnIntentConflict),
        }
    }

    pub(super) fn fail_active_turn(&mut self) -> Result<ScopedExternalId, AdapterError> {
        let id = self.active_turn_id()?;
        let scoped = self.scoped_turn(id.as_str())?;
        self.accept_turn_terminal(id.as_str(), TurnState::Failed)?;
        Ok(scoped)
    }

    fn active_turn_id(&self) -> Result<ExternalId, AdapterError> {
        let active = self.active_turn.as_ref();
        active
            .map(|turn| turn.id.clone())
            .ok_or(AdapterError::TurnUnavailable)
    }

    pub(super) fn finish_turn_start_response(&mut self, id: u64) -> Result<(), AdapterError> {
        if !self.pending_kind(id).is_some_and(RequestKind::starts_turn) {
            return Err(AdapterError::TurnIntentConflict);
        }
        self.turn_starts.consume(id)?;
        self.take_pending(id);
        Ok(())
    }

    fn reserve(&mut self, request: OutgoingRequest) -> Result<OutgoingRequest, AdapterError> {
        if self.pending.len() >= LIMITS.queues.outstanding_rpc_per_session as usize {
            return Err(AdapterError::PendingFull);
        }
        if self.pending_kind(request.id).is_some() {
            return Err(AdapterError::DuplicateRequestId);
        }
        self.pending.push((request.id, request.kind));
        Ok(request)
    }

    fn require_method(
        &self,
        available: impl FnOnce(&NegotiatedMethods) -> bool,
    ) -> Result<(), AdapterError> {
        match self.negotiated.as_ref() {
            Some(methods) if available(methods) => Ok(()),
            _ => Err(AdapterError::CapabilityUnavailable),
        }
    }

    fn scoped(&self, kind: ExternalKind, external_id: ExternalId) -> ScopedExternalId {
        ScopedExternalId {
            binding_digest: self.binding_digest,
            runtime_epoch: self.runtime_epoch,
            session_id: self.session_id.clone(),
            turn_id: None,
            turn_client_message_id: None,
            kind,
            external_id,
        }
    }
}
