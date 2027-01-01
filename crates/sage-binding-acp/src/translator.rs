use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use sage_acp_protocol::{
    contract::{BoundedVec, RequiredText, SafeText},
    intent::{ExternalId, NormalizedPayload, SafeResourceLocation, ToolCategory},
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::COMMAND_RESOURCE_LIMIT;
use sage_core::limits::LIMITS;

use sage_acp_core::{MessageFields, OpenReplies, ToolLedger};

use super::{
    profile::StandardAcpProfile,
    surface::{SessionUpdateKind, UNKNOWN_NOTIFICATION_REASON, UnmappedUpdate, unmapped_update},
};

mod async_activity;
mod coalesce;
mod collaboration;
mod collaboration_parse;
mod decode;
mod diff_content;
mod diff_records;
mod error;
mod focus;
mod fork_cursor;
mod images;
mod open_items;
mod permission_text;
mod permissions;
mod silent_subagents;
mod structural_tools;
mod terminal;
pub(crate) mod tool_classify;
mod tool_detail;
mod tool_execution;
mod tool_input;
mod tool_ledger_ops;
mod tool_mcp;
mod tool_snapshots;
mod tool_web;
mod tools;
pub(crate) mod usage;

pub(crate) use coalesce::StreamCoalescer;
use decode::{
    object, optional_external_key, plan_event, stated_context_window, string, unsupported_event,
    usage_object,
};
pub(crate) use focus::focus_activity_event;
pub(crate) use fork_cursor::encode_fork_params;
mod events;
pub use error::TranslationError;
pub use events::AdapterEvent;
pub use terminal::PromptTerminal;
pub use usage::UsageLimitClassification;

pub(super) const MAX_EVENTS_PER_FRAME: usize = 16;
const MAX_TRACKED_TOOLS: usize = 512;
pub(super) const TEXT_BYTES: usize = 262_144;

pub(crate) use sage_acp_core::ResourceMapper;

pub struct StandardAcpTranslator {
    profile: &'static StandardAcpProfile,
    external_session_id: ExternalId,
    tools: ToolLedger<ToolState>,
    structural: structural_tools::StructuralToolState,
    async_activity: async_activity::AsyncActivityState,
    tool_categories: BTreeMap<String, ToolCategory>,
    tool_labels: BTreeMap<String, SafeText<512>>,
    tool_inputs: BTreeMap<String, SafeText<65536>>,
    command_outcomes: BTreeMap<String, tool_execution::CommandOutcome>,
    command_tail_bytes: usize,
    pending_write_bytes: usize,
    diff_records: BTreeMap<String, diff_records::DiffRecord>,
    command_snapshots: BTreeMap<
        String,
        (
            Option<SafeText<65536>>,
            BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>,
        ),
    >,
    command_snapshot_bytes: usize,
    replies: OpenReplies,
    image_keys: BTreeSet<String>,
    permissions: BTreeMap<String, String>,
    resolved_permissions: BTreeMap<String, String>,
    allowed_tools: Vec<String>,
    settled_reports: BTreeMap<String, ToolState>,
    carry: Vec<AdapterEvent>,
    pending_prompt: Option<String>,
    running_emitted: bool,
    context_window: Option<u32>,
    thought_block: u32,
    message_block: u32,
    fork_cursor: fork_cursor::ForkCursor,
    terminal_request_id: Option<String>,
    terminal_ledger: BTreeMap<String, PromptTerminal>,
    terminal: Option<PromptTerminal>,
}

impl StandardAcpTranslator {
    pub(crate) fn is_sole_pending_tool(&self, tool_id: &str) -> bool {
        self.tools
            .iter()
            .filter(|(_, state)| !state.is_terminal())
            .count()
            == 1
            && self
                .tools
                .get(tool_id)
                .is_some_and(|state| !state.is_terminal())
    }

    pub fn new(
        profile: &'static StandardAcpProfile,
        external_session_id: impl Into<String>,
    ) -> Result<Self, TranslationError> {
        Ok(Self {
            profile,
            external_session_id: RequiredText::new("externalSessionId", external_session_id)?,
            tools: ToolLedger::new(MAX_TRACKED_TOOLS),
            structural: structural_tools::StructuralToolState::default(),
            async_activity: async_activity::AsyncActivityState::default(),
            tool_categories: BTreeMap::new(),
            tool_labels: BTreeMap::new(),
            tool_inputs: BTreeMap::new(),
            command_outcomes: BTreeMap::new(),
            command_tail_bytes: 0,
            pending_write_bytes: 0,
            diff_records: BTreeMap::new(),
            command_snapshots: BTreeMap::new(),
            command_snapshot_bytes: 0,
            replies: OpenReplies::default(),
            image_keys: BTreeSet::new(),
            permissions: BTreeMap::new(),
            resolved_permissions: BTreeMap::new(),
            allowed_tools: Vec::new(),
            settled_reports: BTreeMap::new(),
            carry: Vec::new(),
            pending_prompt: None,
            running_emitted: false,
            context_window: None,
            thought_block: 0,
            message_block: 0,
            fork_cursor: fork_cursor::ForkCursor::default(),
            terminal_request_id: None,
            terminal_ledger: BTreeMap::new(),
            terminal: None,
        })
    }

    pub fn begin_prompt(&mut self, request_id: &str) -> Result<(), TranslationError> {
        let request_id = RequiredText::<512>::new("promptRequestId", request_id)?;
        if self.pending_prompt.is_some() {
            return Err(TranslationError::PromptAlreadyActive);
        }
        self.terminal = None;
        self.terminal_request_id = None;
        self.running_emitted = false;
        self.clear_turn_items();
        self.pending_prompt = Some(request_id.as_str().to_owned());
        Ok(())
    }

    pub fn translate_notification_value(
        &mut self,
        frame: Value,
        resources: &impl ResourceMapper,
    ) -> Result<Vec<AdapterEvent>, TranslationError> {
        if self.terminal.is_some() && !focus::is_async_update(&frame) {
            return Ok(vec![AdapterEvent::IgnoredLate]);
        }
        let method = frame
            .text("method")
            .ok_or(TranslationError::UnexpectedMethod)?;
        if method != "session/update" {
            if frame.get("id").is_some() {
                return Err(TranslationError::UnexpectedMethod);
            }
            return Ok(vec![self.unsupported(method, UNKNOWN_NOTIFICATION_REASON)?]);
        }
        let params = object(&frame, "params")?;
        self.validate_session(params.get("sessionId"))?;
        let update = params
            .object("update")
            .ok_or(TranslationError::MalformedFrame)?;
        let kind = string(update, "sessionUpdate")?;
        let mut events = match SessionUpdateKind::parse(kind) {
            Some(SessionUpdateKind::AgentMessageChunk) => {
                let answer = self.content_event(update, false)?;
                let mut events = self.close_thought_block()?;
                events.push(answer);
                self.push_message_cursor(update, &mut events);
                events
            }
            Some(SessionUpdateKind::AgentThoughtChunk) => {
                let mut events = self.advance_message_block()?;
                events.push(self.content_event(update, true)?);
                self.push_message_cursor(update, &mut events);
                events
            }
            Some(SessionUpdateKind::Plan) => {
                let external_key = self.external_key(update, "plan")?;
                self.admit_open_item(external_key.as_str())?;
                vec![plan_event(update, external_key)?]
            }
            Some(SessionUpdateKind::ToolCall) => {
                let mut events = self.close_thought_block()?;
                events.extend(self.advance_message_block()?);
                let tool = self.tool_call(update, resources)?;
                events.extend(self.replies.held_back().into_iter().map(Into::into));
                events.extend(tool);
                events
            }
            Some(SessionUpdateKind::ToolCallUpdate) => self.tool_update(update, resources)?,
            Some(SessionUpdateKind::UsageUpdate) => {
                let mut events = vec![self.usage_update(update)];
                if silent_subagents::ends_a_step(update) {
                    events.extend(self.replies.held_back().into_iter().map(Into::into));
                }
                events
            }
            Some(
                update_kind @ (SessionUpdateKind::AsyncTaskSpawned
                | SessionUpdateKind::AsyncTaskProgress
                | SessionUpdateKind::AsyncTaskStateUpdate
                | SessionUpdateKind::SubagentSpawned
                | SessionUpdateKind::SubagentStateUpdate),
            ) => self.translate_async_update(update_kind, update)?,
            _ if kind == "cursor_update" => vec![self.cursor_update(update)],
            _ => match unmapped_update(self.profile, kind) {
                UnmappedUpdate::Absorbed => vec![AdapterEvent::Absorbed],
                UnmappedUpdate::Surfaced(reason) => vec![self.unsupported(kind, reason)?],
            },
        };
        self.copy_steps_to_subagent(&mut events)?;
        self.remember_open(&mut events);
        if let Some(running) = self.turn_running() {
            events.insert(0, running);
        }
        Ok(events)
    }

    fn usage_update(&mut self, update: &Map<String, Value>) -> AdapterEvent {
        let usage = usage_object(update);
        if let Some(window) = stated_context_window(usage) {
            self.context_window = Some(window);
        }
        match usage
            .number("used")
            .filter(|_| self.pending_prompt.is_some())
        {
            Some(used) => AdapterEvent::Usage(NormalizedPayload::Usage {
                input_tokens: used,
                output_tokens: 0,
                context_window: self.context_window,
            }),
            None => AdapterEvent::Absorbed,
        }
    }

    pub(super) fn turn_running(&mut self) -> Option<AdapterEvent> {
        if self.running_emitted || self.pending_prompt.is_none() {
            return None;
        }
        self.running_emitted = true;
        Some(AdapterEvent::TurnRunning)
    }

    pub(super) fn turn_scope(&self) -> Option<&str> {
        self.pending_prompt.as_deref()
    }

    pub(super) fn external_key(
        &self,
        update: &Map<String, Value>,
        fallback: &str,
    ) -> Result<ExternalId, TranslationError> {
        optional_external_key(update, fallback, self.turn_scope())
    }

    pub(super) fn unsupported(
        &self,
        kind: &str,
        summary: &str,
    ) -> Result<AdapterEvent, TranslationError> {
        unsupported_event(kind, summary, self.turn_scope())
    }

    fn validate_session(&self, value: Option<&Value>) -> Result<(), TranslationError> {
        let incoming = value
            .and_then(Value::as_str)
            .ok_or(TranslationError::MalformedFrame)?;
        let incoming = RequiredText::<512>::new("externalSessionId", incoming)?;
        if incoming != self.external_session_id {
            return Err(TranslationError::ForeignId);
        }
        Ok(())
    }

    fn content_event(
        &mut self,
        update: &Map<String, Value>,
        thought: bool,
    ) -> Result<AdapterEvent, TranslationError> {
        let content = update
            .object("content")
            .ok_or(TranslationError::MalformedFrame)?;
        match string(content, "type")? {
            "text" => self.text_event(update, content, thought),
            "image" if !thought => self.image_event(update, content),
            _ => self.unsupported("agent_message_content", "Non-text content is not admitted"),
        }
    }

    fn text_event(
        &mut self,
        update: &Map<String, Value>,
        content: &Map<String, Value>,
        thought: bool,
    ) -> Result<AdapterEvent, TranslationError> {
        let external_key = self.external_key(
            update,
            &if thought {
                self.thought_base()
            } else {
                self.message_base()
            },
        )?;
        let chunk = string(content, "text")?;
        let key = external_key.as_str();
        if !self.replies.has_stream(key)
            && self.tracked_item_count() >= LIMITS.wire.items_per_turn as usize
        {
            return Err(TranslationError::ItemLimit);
        }
        self.replies.append(key, chunk);
        let shown = self.replies.text(key, decode::chunk_complete(update));
        let safe_snapshot = SafeText::<TEXT_BYTES>::new("text", shown)?;
        let payload = if thought {
            NormalizedPayload::ThoughtSummary {
                summary: safe_snapshot,
                duration_ms: None,
                estimated_tokens: None,
            }
        } else {
            NormalizedPayload::Text {
                text: safe_snapshot,
                phase: None,
            }
        };
        Ok(AdapterEvent::Item {
            external_key,
            lifecycle: ItemLifecycle::Streaming,
            tool_state: None,
            payload,
        })
    }

    pub(super) fn tracked_item_count(&self) -> usize {
        self.replies
            .tracked()
            .saturating_add(self.tools.len())
            .saturating_add(self.structural.collaboration_count())
            .saturating_add(self.image_keys.len())
    }

    fn clear_turn_items(&mut self) {
        self.tools.clear();
        self.structural.clear();
        self.async_activity.clear_turn();
        self.tool_categories.clear();
        self.tool_labels.clear();
        self.tool_inputs.clear();
        self.command_outcomes.clear();
        self.command_tail_bytes = 0;
        self.pending_write_bytes = 0;
        self.diff_records.clear();
        self.settled_reports.clear();
        self.carry.clear();
        self.command_snapshots.clear();
        self.command_snapshot_bytes = 0;
        self.replies = OpenReplies::default();
        self.image_keys.clear();
        self.permissions.clear();
        self.thought_block = 0;
        self.message_block = 0;
        if self.terminal == Some(PromptTerminal::Completed) {
            self.fork_cursor.finish_completed();
        } else {
            self.fork_cursor.reset();
        }
    }
}
