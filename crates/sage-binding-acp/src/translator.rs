use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use sage_acp_core::{MessageFields, OpenReplies, ToolLedger};
use sage_acp_protocol::{
    contract::{RequiredText, SafeText},
    intent::{ExternalId, NormalizedPayload},
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::LIMITS;

use super::{
    profile::StandardAcpProfile,
    surface::{UNKNOWN_NOTIFICATION_REASON, UnmappedUpdate, unmapped_update},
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
mod images;
mod open_items;
mod ordered;
mod permission_text;
mod permissions;
mod structural_tools;
mod terminal;
pub(crate) mod tool_classify;
mod tool_detail;
mod tool_execution;
mod tool_input;
mod tool_ledger_ops;
pub(crate) mod tool_mcp;
mod tool_snapshots;
mod tool_web;
mod tools;
pub(crate) mod usage;

pub(crate) use coalesce::StreamCoalescer;
use decode::{object, plan_event, string, turn_scoped_key, unsupported_event};
pub(crate) use focus::focus_activity_event;
mod events;
pub use error::TranslationError;
pub use events::AdapterEvent;
pub use terminal::PromptTerminal;
pub use usage::UsageLimitClassification;

pub(super) const MAX_EVENTS_PER_FRAME: usize = 16;
const MAX_TRACKED_TOOLS: usize = 512;
pub(super) const TEXT_BYTES: usize = 262_144;

type Fields = Map<String, Value>;
type Translated = Result<Vec<AdapterEvent>, TranslationError>;

pub(crate) use sage_acp_core::ResourceMapper;

pub struct StandardAcpTranslator {
    profile: &'static StandardAcpProfile,
    external_session_id: ExternalId,
    tools: ToolLedger<ToolState>,
    turn: TurnItems,
    async_activity: async_activity::AsyncActivityState,
    resolved_permissions: BTreeMap<String, String>,
    allowed_tools: Vec<String>,
    pending_prompt: Option<String>,
    running_emitted: bool,
    context_window: Option<u32>,
    terminal_ledger: BTreeMap<String, PromptTerminal>,
    terminal: Option<(String, PromptTerminal)>,
}

#[derive(Default)]
struct TurnItems {
    records: BTreeMap<String, tool_execution::ToolRecord>,
    diffs: BTreeMap<String, diff_records::DiffRecord>,
    plan_tools: BTreeSet<String>,
    last_plan: Option<NormalizedPayload>,
    collaborations: collaboration::Collaborations,
    focus_tools: ordered::Ordered<String>,
    replies: OpenReplies,
    image_keys: BTreeSet<String>,
    permissions: BTreeMap<String, String>,
    carry: Vec<AdapterEvent>,
    thought_block: u32,
    message_block: u32,
}

impl StandardAcpTranslator {
    pub(crate) fn is_sole_pending_tool(&self, tool_id: &str) -> bool {
        let mut pending = self.tools.iter().filter(|(_, state)| !state.is_terminal());
        pending.next().is_some_and(|(id, _)| id == tool_id) && pending.next().is_none()
    }

    pub fn new(
        profile: &'static StandardAcpProfile,
        external_session_id: impl Into<String>,
    ) -> Result<Self, TranslationError> {
        Ok(Self {
            profile,
            external_session_id: RequiredText::new("externalSessionId", external_session_id)?,
            tools: ToolLedger::new(MAX_TRACKED_TOOLS),
            turn: TurnItems::default(),
            async_activity: Default::default(),
            resolved_permissions: BTreeMap::new(),
            allowed_tools: Vec::new(),
            pending_prompt: None,
            running_emitted: false,
            context_window: None,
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
        self.running_emitted = false;
        self.clear_turn_items();
        self.pending_prompt = Some(request_id.as_str().to_owned());
        Ok(())
    }

    pub fn translate_notification_value(
        &mut self,
        frame: Value,
        resources: &impl ResourceMapper,
    ) -> Translated {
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
        let mut events = match kind {
            "agent_message_chunk" => {
                let answer = self.content_event(update, false)?;
                with_last(self.close_thought_block()?, answer)
            }
            "agent_thought_chunk" => {
                let closed = self.advance_message_block()?;
                with_last(closed, self.content_event(update, true)?)
            }
            "plan" => {
                let external_key = self.external_key(update, "plan")?;
                self.admit_item(self.turn.replies.is_open(external_key.as_str()))?;
                vec![plan_event(update, external_key)?]
            }
            "tool_call" => {
                let mut events = self.close_thought_block()?;
                events.extend(self.advance_message_block()?);
                let tool = self.tool_call(update, resources)?;
                events.extend(self.turn.replies.held_back().into_iter().map(Into::into));
                events.extend(tool);
                events
            }
            "tool_call_update" => self.tool_update(update, resources)?,
            "usage_update" => vec![self.usage_update(update)],
            _ if focus::is_async_kind(kind) => self.translate_async_update(kind, update)?,
            _ => match unmapped_update(self.profile, kind) {
                UnmappedUpdate::Absorbed => vec![AdapterEvent::Absorbed],
                UnmappedUpdate::Surfaced(reason) => vec![self.unsupported(kind, reason)?],
            },
        };
        self.remember_open(&mut events);
        if let Some(running) = self.turn_running() {
            events.insert(0, running);
        }
        Ok(events)
    }

    fn usage_update(&mut self, update: &Fields) -> AdapterEvent {
        let usage = update.object("usage").unwrap_or(update);
        let window = usage.get("contextWindow").or_else(|| usage.get("size"));
        self.context_window = window
            .and_then(|window| window.as_u64()?.try_into().ok())
            .or(self.context_window);
        match usage.number("used") {
            Some(used) if self.pending_prompt.is_some() => {
                AdapterEvent::Usage(NormalizedPayload::Usage {
                    input_tokens: used,
                    output_tokens: 0,
                    context_window: self.context_window,
                })
            }
            _ => AdapterEvent::Absorbed,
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
        update: &Fields,
        fallback: &str,
    ) -> Result<ExternalId, TranslationError> {
        match update.text("itemId") {
            Some(stated) => Ok(RequiredText::new("externalItemId", stated)?),
            None => turn_scoped_key(fallback, self.turn_scope()),
        }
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
        if RequiredText::new("externalSessionId", incoming)? == self.external_session_id {
            Ok(())
        } else {
            Err(TranslationError::ForeignId)
        }
    }

    fn content_event(
        &mut self,
        update: &Fields,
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
        update: &Fields,
        content: &Fields,
        thought: bool,
    ) -> Result<AdapterEvent, TranslationError> {
        let base = if thought {
            self.thought_base()
        } else {
            self.message_base()
        };
        let external_key = self.external_key(update, &base)?;
        let chunk = string(content, "text")?;
        let key = external_key.as_str();
        self.admit_item(self.turn.replies.has_stream(key))?;
        self.turn.replies.append(key, chunk);
        let complete = update
            .object("_meta")
            .and_then(|meta| meta.flag("complete"));
        let shown = self.turn.replies.text(key, complete == Some(true));
        let text = SafeText::<TEXT_BYTES>::new("text", shown)?;
        let payload = if thought {
            NormalizedPayload::ThoughtSummary {
                summary: text,
                duration_ms: None,
                estimated_tokens: None,
            }
        } else {
            NormalizedPayload::Text { text, phase: None }
        };
        Ok(AdapterEvent::item(
            external_key,
            ItemLifecycle::Streaming,
            payload,
        ))
    }

    pub(super) fn has_item_room(&self) -> bool {
        let tracked = self.turn.replies.tracked()
            + self.tools.len()
            + self.turn.collaborations.tracks.len()
            + self.turn.image_keys.len();
        tracked < LIMITS.wire.items_per_turn as usize
    }

    pub(super) fn admit_item(&self, known: bool) -> Result<(), TranslationError> {
        if known || self.has_item_room() {
            Ok(())
        } else {
            Err(TranslationError::ItemLimit)
        }
    }

    fn clear_turn_items(&mut self) {
        self.tools.clear();
        self.turn = TurnItems::default();
    }
}

fn with_last(mut events: Vec<AdapterEvent>, last: AdapterEvent) -> Vec<AdapterEvent> {
    events.push(last);
    events
}
