mod commands;
mod dialog;
pub(crate) use dialog::PendingUiRequest;
mod events;
mod fingerprint;
mod initialization;
mod lifecycle;
pub(crate) mod payload;
mod pending;
pub(crate) mod plan;
mod responses;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::{Map, Value};

use self::fingerprint::response_fingerprint;
use self::initialization::InitializationIntent;
use self::lifecycle::{TurnLifecycle, TurnPhase};
use self::payload::{parse_models, parse_state};
use self::pending::{CompletedResponse, PendingKind, PendingRequest};
#[cfg(any(test, feature = "test-support"))]
use super::decode::decode_record;
use super::{
    decode::{EXTERNAL_ID_BYTES, Record, Response, validate_opaque_text},
    manifest::LaunchAdmission,
    protocol::{
        AdapterError, AdapterOutput, NativeRequest, Operation, Outbound, TerminalOutcome,
        ToolOutcome,
    },
};

const PENDING_COMMANDS: usize = 16;
const COMPLETED_COMMANDS: usize = 32;
const EVICTED_COMPLETED_COMMANDS: usize = 256;
const TOOLS_PER_TURN: usize = 512;
const UNKNOWN_KINDS_PER_TURN: usize = 32;

const SESSION_NAME_BYTES: usize = sage_acp_protocol::intent::session_event::SESSION_TITLE_BYTES;

#[derive(Debug)]
struct ActiveTurn {
    extension_messages: u8,

    injected_user_messages: VecDeque<[u8; 32]>,
    turn_key: String,
    prompt_command_id: String,
    lifecycle: TurnLifecycle,
    authority_denied: bool,
    tools: sage_acp_core::ToolLedger<Option<ToolOutcome>>,
    compaction_active: bool,
    compaction_failure_shown: bool,
    thought_active: bool,
    settlement_outcome: TerminalOutcome,
    settlement_message: Option<String>,
    retry_attempt: Option<u64>,
    retry_notices: u8,
    retry_failed: bool,
    retry_final_error: Option<String>,
    retry_waiting: Option<u64>,
    unknown_kinds: BTreeSet<String>,
    unknown_suppression_emitted: bool,

    last_reply: Option<Box<Value>>,
    dropped_frame: bool,
    reply_open: bool,
}

#[derive(Debug)]
pub(crate) struct PiTranslator {
    pub(crate) bridge_tools: bool,
    epoch: u64,
    next_command: u64,
    launch_admission: Option<LaunchAdmission>,
    pending: BTreeMap<String, PendingRequest>,
    completed: BTreeMap<String, CompletedResponse>,
    completed_order: VecDeque<String>,
    evicted_completed: BTreeSet<String>,
    evicted_completed_order: VecDeque<String>,
    active: Option<ActiveTurn>,
    initialization: Option<InitializationIntent>,
    pending_ui: Option<PendingUiRequest>,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) question_clock: Option<std::sync::Arc<std::sync::Mutex<std::time::Instant>>>,
    pending_thinking: Option<(String, String)>,

    pending_auto_compaction: Option<(String, bool)>,
    resuming: Option<String>,
    closed_config_requests: BTreeSet<String>,
}

pub(crate) const ANSWER_ID: &str = "answer";

pub(crate) const BRIDGE_WRITE_METHOD: &str = "sage-write";

impl PiTranslator {
    pub(crate) fn accept_oversized_response(
        &self,
        id: &sage_acp_core::EnvelopeId,
    ) -> sage_acp_core::OversizedResponseOutcome {
        if id
            .as_str()
            .is_some_and(|key| self.pending.contains_key(key))
        {
            sage_acp_core::OversizedResponseOutcome::Violation
        } else {
            sage_acp_core::OversizedResponseOutcome::Unknown
        }
    }

    pub(crate) fn note_oversize_notification(
        &mut self,
        method: Option<sage_acp_core::BoundedMethodTag>,
        bytes: u64,
    ) {
        tracing::warn!(
            method = method.as_ref().map_or("unknown", |m| m.as_str()),
            bytes,
            "Pi skipped an oversized event exceeding frame byte limit"
        );
        self.note_dropped_frame();
    }

    pub(crate) fn waiting_to_retry(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|turn| turn.retry_waiting.is_some())
    }

    pub(crate) fn permission_waiting_for(&self, id: &str) -> bool {
        self.pending_ui
            .as_ref()
            .is_some_and(|request| request.id == id)
    }

    pub(crate) fn pending_ui(&self) -> Option<&PendingUiRequest> {
        self.pending_ui.as_ref()
    }

    pub(crate) fn take_pending_ui(&mut self) -> Option<PendingUiRequest> {
        self.pending_ui.take()
    }

    pub(crate) fn remember_pending_ui(&mut self, request: PendingUiRequest) {
        self.pending_ui = Some(request);
    }

    fn admitted(epoch: u64, admission: LaunchAdmission) -> Self {
        debug_assert!(admission.capabilities().prompt());
        debug_assert!(!admission.capabilities().write_tools());
        Self::new(epoch, Some(admission))
    }

    pub(crate) fn native_admitted(epoch: u64) -> Self {
        Self::admitted(epoch, LaunchAdmission::read_only())
    }

    #[cfg(any(
        test,
        feature = "test-support",
        all(windows, feature = "fixture", debug_assertions)
    ))]
    pub(crate) fn fixture_admitted(epoch: u64) -> Self {
        Self::admitted(epoch, LaunchAdmission::fixture())
    }

    #[cfg(test)]
    pub(crate) fn unavailable(epoch: u64) -> Self {
        Self::new(epoch, None)
    }

    fn new(epoch: u64, launch_admission: Option<LaunchAdmission>) -> Self {
        Self {
            bridge_tools: false,
            epoch,
            next_command: 0,
            launch_admission,
            pending: BTreeMap::new(),
            completed: BTreeMap::new(),
            completed_order: VecDeque::new(),
            evicted_completed: BTreeSet::new(),
            evicted_completed_order: VecDeque::new(),
            active: None,
            initialization: None,
            pending_ui: None,
            #[cfg(any(test, feature = "test-support"))]
            question_clock: None,
            pending_thinking: None,
            pending_auto_compaction: None,
            resuming: None,
            closed_config_requests: BTreeSet::new(),
        }
    }

    pub(crate) fn begin(&mut self, operation: Operation) -> Result<Vec<Outbound>, AdapterError> {
        match operation {
            Operation::RefreshConfiguration => self.one(PendingKind::Configuration, Map::new()),
            Operation::RefreshModels => self.one(PendingKind::ConfigurationModels, Map::new()),
            Operation::Initialize => self.begin_initialize(),
            Operation::GetModels => self.one(PendingKind::Models, Map::new()),
            Operation::SetModel { provider, id } => {
                validate_id("provider", &provider)?;
                validate_id("model ID", &id)?;
                let mut fields = Map::new();
                fields.insert("provider".into(), Value::String(provider));
                fields.insert("modelId".into(), Value::String(id));
                self.one(PendingKind::SetModel, fields)
            }
            Operation::GetCommands => self.one(PendingKind::Commands, Map::new()),
            Operation::GetThinkingLevels => self.one(PendingKind::ThinkingLevels, Map::new()),
            Operation::SetThinkingLevel { level } => {
                if self.pending_thinking.is_some() || !valid_thinking_level(&level) {
                    return Err(AdapterError::Malformed);
                }
                let mut fields = Map::new();
                fields.insert("level".into(), Value::String(level.clone()));
                let outbound = self.issue(PendingKind::SetThinkingLevel, fields)?;
                self.pending_thinking = Some((outbound.command_id.clone(), level));
                Ok(vec![outbound])
            }
            Operation::SetAutoCompaction { enabled } => {
                if self.pending_auto_compaction.is_some() {
                    return Err(AdapterError::Malformed);
                }
                let mut fields = Map::new();
                fields.insert("enabled".into(), Value::Bool(enabled));
                let outbound = self.issue(PendingKind::SetAutoCompaction, fields)?;
                self.pending_auto_compaction = Some((outbound.command_id.clone(), enabled));
                Ok(vec![outbound])
            }
            Operation::NewSession | Operation::Resume { .. } => {
                if !self.pending.is_empty()
                    || self
                        .active
                        .as_ref()
                        .is_some_and(|turn| turn.lifecycle.terminal().is_none())
                {
                    return Err(AdapterError::SessionTransitionBusy);
                }
                let Operation::Resume { session_id, path } = operation else {
                    return self.one(PendingKind::NewSession, Map::new());
                };
                validate_id("session ID", &session_id)?;
                let mut fields = Map::new();
                fields.insert("sessionPath".into(), Value::String(path));
                let outbound = self.one(PendingKind::Resume, fields)?;
                self.resuming = Some(session_id);
                Ok(outbound)
            }
            Operation::Prompt {
                turn_key,
                message,
                images,
            } => self.begin_prompt(turn_key, message, images),
            Operation::Compact {
                turn_key,
                instructions,
            } => self.begin_compact(turn_key, instructions),
            Operation::Steer { message, images } => self.begin_steer(message, images),
            Operation::ClearQueue => self.one(PendingKind::ClearQueue, Map::new()),
            Operation::Abort => {
                if self
                    .active
                    .as_ref()
                    .ok_or(AdapterError::StaleIntent)?
                    .lifecycle
                    .terminal()
                    .is_some()
                {
                    return Err(AdapterError::StaleIntent);
                }

                let outbound = self.one(PendingKind::Abort, Map::new())?;
                self.active
                    .as_mut()
                    .ok_or(AdapterError::StaleIntent)?
                    .lifecycle
                    .request_abort();
                Ok(outbound)
            }
            Operation::GetState => self.one(PendingKind::State, Map::new()),
            Operation::Native(request) => {
                if let NativeRequest::SessionName { name } = &request {
                    validate_opaque_text(name, SESSION_NAME_BYTES)
                        .map_err(|_| AdapterError::Limit("session name"))?;
                }
                self.one(
                    PendingKind::Native(request.command()),
                    request.into_fields(),
                )
            }
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn ingest(&mut self, record: &[u8]) -> Result<Vec<AdapterOutput>, AdapterError> {
        self.ingest_record(decode_record(record)?)
    }

    pub(super) fn ingest_record(
        &mut self,
        record: Record,
    ) -> Result<Vec<AdapterOutput>, AdapterError> {
        match record {
            Record::Response(response) => self.ingest_response(response),
            Record::Event { kind, value } => self.ingest_event(&kind, &value),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn pending_count(&self) -> usize {
        self.pending.len()
    }

    pub(crate) fn model_config_pending(&self) -> bool {
        self.pending.iter().any(|(id, request)| {
            request.kind.is_config() && !self.is_closed_config_read(id, request.kind)
        })
    }

    pub(crate) fn thinking_levels_request_id(&self) -> Option<&str> {
        self.pending.iter().find_map(|(id, request)| {
            (request.kind == PendingKind::ThinkingLevels
                && !self.is_closed_config_read(id, request.kind))
            .then_some(id.as_str())
        })
    }

    pub(crate) fn sole_optional_discovery_request_id(&self, command: &str) -> Option<&str> {
        let kind = match command {
            "get_available_thinking_levels" => PendingKind::ThinkingLevels,
            "get_commands" => PendingKind::Commands,
            _ => return None,
        };
        let mut requests = self
            .pending
            .iter()
            .filter(|(_, request)| request.kind == kind);
        let (id, _) = requests.next()?;
        requests.next().is_none().then_some(id.as_str())
    }

    fn is_closed_config_read(&self, id: &str, kind: PendingKind) -> bool {
        matches!(kind, PendingKind::State | PendingKind::ThinkingLevels)
            && self.closed_config_requests.contains(id)
    }
}

fn validate_id(field: &'static str, value: &str) -> Result<(), AdapterError> {
    validate_opaque_text(value, EXTERNAL_ID_BYTES).map_err(|_| AdapterError::Limit(field))
}

pub(crate) fn valid_thinking_level(level: &str) -> bool {
    matches!(
        level,
        "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
    )
}
