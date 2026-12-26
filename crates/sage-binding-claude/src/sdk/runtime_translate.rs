use std::collections::BTreeMap;

use super::{
    tools::ToolSpec,
    tools_result::{spec_execution, spec_input_summary},
};
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{ExternalId, NormalizedPayload, SafeResourceLocation, ToolCategory, ToolExecution},
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::{COMMAND_RESOURCE_LIMIT, LIMITS};

use sage_acp_core::{
    AdapterEvent, AdapterIdentity, AdapterRuntimeError, OpenReplies, OrAdapterError,
    ResourceMapper, ShownReply, ToolLedger, normalized_label_text,
};

#[path = "runtime_translate_diffs.rs"]
mod diffs;
#[path = "runtime_translate_permission_text.rs"]
mod permission_text;
#[path = "runtime_translate_permissions.rs"]
pub(super) mod permissions;
#[path = "runtime_translate_progress.rs"]
mod progress;
#[path = "runtime_translate_subagents.rs"]
mod subagents;
#[path = "runtime_translate_turn.rs"]
mod turn;

use progress::{map_locations, turn_scoped_key};
pub(in crate::sdk) use turn::{auth_refusal_detail, conversation_missing};

const MAX_TRACKED_TOOLS: usize = 1_024;

pub(super) struct Turn<'a> {
    pub id: AdapterIdentity,
    pub resources: &'a dyn ResourceMapper,
    pub out: Vec<AdapterEvent>,
}

impl Turn<'_> {
    pub(super) fn is_open(&self) -> bool {
        self.id.turn_id.is_some()
    }

    pub(super) fn turn_id(&self) -> Result<AdapterIdentity, AdapterRuntimeError> {
        self.is_open().then(|| self.id.clone()).or_frame()
    }

    fn item_id(&self, key: &ExternalId) -> Result<AdapterIdentity, AdapterRuntimeError> {
        let mut id = self.turn_id()?;
        id.external_id = key.clone();
        Ok(id)
    }

    fn item(
        &mut self,
        key: &ExternalId,
        lifecycle: ItemLifecycle,
        tool_state: Option<ToolState>,
        payload: NormalizedPayload,
    ) -> Result<(), AdapterRuntimeError> {
        self.out.push(AdapterEvent::Item {
            id: self.item_id(key)?,
            lifecycle,
            tool_state,
            payload,
        });
        Ok(())
    }

    pub(super) fn replies(
        &mut self,
        replies: impl IntoIterator<Item = ShownReply>,
    ) -> Result<(), AdapterRuntimeError> {
        for reply in replies {
            self.item(&reply.external_key, reply.lifecycle, None, reply.payload)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub(super) struct TrackedTool {
    pub row: ExternalId,
    pub state: ToolState,
    pub category: ToolCategory,
    pub label: SafeText<512>,
    pub generic_label: bool,
    pub input_summary: Option<SafeText<65536>>,
    pub output_summary: Option<SafeText<65536>>,
    pub locations: BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>,
    pub execution: ToolExecution,
}

impl TrackedTool {
    fn new(
        row: ExternalId,
        spec: &ToolSpec,
        resources: &dyn ResourceMapper,
    ) -> Result<Self, AdapterRuntimeError> {
        let named = spec
            .diffs
            .first()
            .and_then(|first| diffs::file_label(first, resources));
        let generic_label = named.is_none() && spec.generic_label;
        let label = named.or_else(|| {
            let shown = [spec.label.trim(), spec.name.trim()].into_iter();
            shown
                .filter_map(|text| normalized_label_text("toolLabel", text).ok())
                .find(|label| !label.as_str().trim().is_empty())
        });
        Ok(Self {
            row,
            state: ToolState::InProgress,
            category: spec.category,
            label: label.map_or_else(|| SafeText::new("toolLabel", "Tool").or_frame(), Ok)?,
            generic_label,
            input_summary: spec_input_summary(spec, &resources.lexical_roots()),
            output_summary: None,
            locations: map_locations(&spec.paths, resources)?,
            execution: spec_execution(spec),
        })
    }

    fn payload(&self) -> NormalizedPayload {
        NormalizedPayload::ToolCall {
            category: self.category,
            label: self.label.clone(),
            input_summary: self.input_summary.clone(),
            output_summary: self.output_summary.clone(),
            locations: self.locations.clone(),
            command_activity: Default::default(),
            execution: self.execution.clone(),
        }
    }
}

#[derive(Debug)]
pub(super) struct SdkTranslator {
    turn_scope: Option<String>,
    turn_running_emitted: bool,
    tools: ToolLedger<TrackedTool>,
    pub(super) replies: OpenReplies,
    thought_block: usize,
    thought_tokens: Option<u32>,
    compaction_count: usize,
    context_window: Option<u64>,
    diffs: diffs::DiffStore,
    children: BTreeMap<String, subagents::ChildRow>,
    pub(super) denials: BTreeMap<String, permissions::DenialRecord>,
    denials_reserved: u64,
}

impl Default for SdkTranslator {
    fn default() -> Self {
        Self {
            turn_scope: None,
            turn_running_emitted: false,
            tools: ToolLedger::new(MAX_TRACKED_TOOLS),
            replies: OpenReplies::default(),
            thought_block: 0,
            thought_tokens: None,
            compaction_count: 0,
            context_window: None,
            diffs: diffs::DiffStore::default(),
            children: BTreeMap::new(),
            denials: BTreeMap::new(),
            denials_reserved: 0,
        }
    }
}

impl SdkTranslator {
    pub(super) fn start_over(&mut self, scope: Option<&str>) {
        *self = Self {
            turn_scope: scope.map(str::to_owned),
            context_window: self.context_window,
            children: std::mem::take(&mut self.children),
            denials: std::mem::take(&mut self.denials),
            denials_reserved: self.denials_reserved,
            ..Self::default()
        };
    }

    fn has_room_for_an_item(&self) -> Result<(), AdapterRuntimeError> {
        let tracked = self.tools.len() + self.replies.tracked();
        let room = tracked < LIMITS.wire.items_per_turn as usize;
        room.then_some(()).ok_or(AdapterRuntimeError::BatchCount)
    }

    fn scoped(&self, key: &str) -> Result<ExternalId, AdapterRuntimeError> {
        turn_scoped_key(key, self.turn_scope.as_deref())
    }

    pub(super) fn ensure_running(
        &mut self,
        turn: &mut Turn<'_>,
    ) -> Result<(), AdapterRuntimeError> {
        if !self.turn_running_emitted && turn.is_open() {
            turn.out.push(AdapterEvent::Turn {
                id: turn.turn_id()?,
                state: sage_acp_protocol::lifecycle::TurnState::Running,
            });
            self.turn_running_emitted = true;
        }
        Ok(())
    }

    pub(super) fn translate_text(
        &mut self,
        item_id: Option<String>,
        text: String,
        complete: bool,
        turn: &mut Turn<'_>,
    ) -> Result<(), AdapterRuntimeError> {
        self.ensure_running(turn)?;
        self.close_thought(turn)?;
        let key = self.scoped(item_id.as_deref().unwrap_or("reply"))?;
        self.push_reply_chunk(&key, &text, complete, false, turn)
    }

    fn thought_key(&self) -> Result<ExternalId, AdapterRuntimeError> {
        match self.thought_block {
            0 => self.scoped("thought"),
            block => self.scoped(&format!("thought-{block}")),
        }
    }

    pub(super) fn translate_thought(
        &mut self,
        text: String,
        estimated_tokens: Option<u32>,
        turn: &mut Turn<'_>,
    ) -> Result<(), AdapterRuntimeError> {
        self.ensure_running(turn)?;
        self.thought_tokens = self.thought_tokens.max(estimated_tokens);
        let key = self.thought_key()?;
        self.push_reply_chunk(&key, &text, false, true, turn)
    }

    fn push_reply_chunk(
        &mut self,
        key: &ExternalId,
        chunk: &str,
        complete: bool,
        is_thought: bool,
        turn: &mut Turn<'_>,
    ) -> Result<(), AdapterRuntimeError> {
        if !self.replies.has_stream(key.as_str()) {
            self.has_room_for_an_item()?;
        }
        if self.replies.room(key.as_str()) == 0 {
            return Ok(());
        }
        let superseded = self.replies.close_superseded(key.as_str(), |open| {
            matches!(open, NormalizedPayload::ThoughtSummary { .. }) == is_thought
        });
        turn.replies(superseded)?;
        if !self.replies.append(key.as_str(), chunk) {
            return Ok(());
        }
        let shown = self.replies.text(key.as_str(), complete);
        let safe = SafeText::new("text", shown).or_frame()?;
        let payload = if is_thought {
            NormalizedPayload::ThoughtSummary {
                summary: safe,
                duration_ms: None,
                estimated_tokens: self.thought_tokens,
            }
        } else {
            NormalizedPayload::Text {
                text: safe,
                phase: None,
            }
        };
        self.replies.remember(key, &payload);
        turn.item(key, ItemLifecycle::Streaming, None, payload)
    }

    pub(super) fn close_thought(&mut self, turn: &mut Turn<'_>) -> Result<(), AdapterRuntimeError> {
        let key = self.thought_key()?;
        self.thought_tokens = None;
        if let Some(reply) = self.replies.close(key.as_str()) {
            self.thought_block = self.thought_block.saturating_add(1);
            turn.replies([reply])?;
        }
        Ok(())
    }
}
