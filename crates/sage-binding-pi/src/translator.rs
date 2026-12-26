mod commands;
mod dialog;
pub(crate) use dialog::PendingUiRequest;
mod events;
mod lifecycle;
pub(crate) mod payload;
pub(crate) mod plan;
mod responses;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use sage_acp_protocol::lifecycle::{ToolState, TurnState};
use serde_json::Value;

use self::lifecycle::{TurnLifecycle, TurnPhase};
#[cfg(test)]
use super::decode::decode_record;
use super::{
    decode::{EXTERNAL_ID_BYTES, Record, Response, validate_opaque_text},
    protocol::{AdapterError, AdapterOutput, Request},
};

const PENDING_COMMANDS: usize = 16;
const COMPARED_REPLIES: usize = 32;
const KNOWN_REPLIES: usize = COMPARED_REPLIES + 256;
const TOOLS_PER_TURN: usize = 512;
const UNKNOWN_KINDS_PER_TURN: usize = 32;

const SESSION_NAME_BYTES: usize = sage_acp_protocol::intent::session_event::SESSION_TITLE_BYTES;

#[derive(Debug, Default)]
struct ActiveTurn {
    extension_messages: u8,

    injected_user_messages: VecDeque<[u8; 32]>,
    turn_key: String,
    prompt_command_id: String,
    lifecycle: TurnLifecycle,
    authority_denied: bool,
    tools: Tools,
    compaction_active: bool,
    compaction_failure_shown: bool,
    thought_active: bool,
    settlement_outcome: Option<TurnState>,
    settlement_message: Option<String>,
    retry: Retry,
    unknown_kinds: BTreeSet<String>,
    unknown_suppression_emitted: bool,

    last_reply: Option<Box<Value>>,
    dropped_frame: bool,
    reply_open: bool,
}

#[derive(Debug)]
struct Tools(sage_acp_core::ToolLedger<Option<ToolState>>);

impl Default for Tools {
    fn default() -> Self {
        Self(sage_acp_core::ToolLedger::new(TOOLS_PER_TURN))
    }
}

#[derive(Debug, Default)]
struct Retry {
    attempt: Option<u64>,
    notices: u8,
    failed: bool,
    final_error: Option<String>,
    waiting: Option<u64>,
}

impl ActiveTurn {
    fn settled(&self) -> bool {
        self.lifecycle.terminal().is_some()
    }
}

#[derive(Debug)]
struct PendingRequest {
    request: Request,

    turn_command: Option<String>,

    claimed_echo: Option<[u8; 32]>,
    closed: bool,
}

#[derive(Debug)]
struct Answered {
    id: String,
    command: &'static str,
    digest: u64,
}

#[derive(Debug, Default)]
pub(crate) struct PiTranslator {
    pub(crate) bridge_tools: bool,
    epoch: u64,
    next_command: u64,
    admitted: bool,
    pending: BTreeMap<String, PendingRequest>,
    answered: VecDeque<Answered>,
    active: Option<ActiveTurn>,
    initialization: Option<[String; 2]>,
    pending_ui: Option<PendingUiRequest>,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) question_clock: Option<std::sync::Arc<std::sync::Mutex<std::time::Instant>>>,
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
            .is_some_and(|turn| turn.retry.waiting.is_some())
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

    pub(crate) fn admitted(epoch: u64) -> Self {
        Self {
            epoch,
            admitted: true,
            ..Self::default()
        }
    }

    fn running(&self) -> Option<&ActiveTurn> {
        self.active.as_ref().filter(|turn| !turn.settled())
    }

    fn denied(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|turn| turn.authority_denied)
    }

    #[cfg(test)]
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

    pub(crate) fn model_config_pending(&self) -> bool {
        self.pending.values().any(|pending| {
            pending.request.is_setting() || (pending.request.is_config() && !pending.closed)
        })
    }

    pub(crate) fn configuration_refresh_pending(&self) -> bool {
        self.pending.values().any(|PendingRequest { request, .. }| {
            request.reads_config()
                || matches!(request, Request::SetModel | Request::SetThinkingLevel(_))
        })
    }

    pub(crate) fn set_model_pending(&self) -> bool {
        self.pending
            .values()
            .any(|pending| pending.request == Request::SetModel)
    }

    pub(crate) fn sole_optional_discovery_request_id(&self, command: &str) -> Option<&str> {
        if !matches!(command, "get_available_thinking_levels" | "get_commands") {
            return None;
        }
        let mut requests = self
            .pending
            .iter()
            .filter(|(_, pending)| pending.request.command() == command);
        let (id, _) = requests.next()?;
        requests.next().is_none().then_some(id.as_str())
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
