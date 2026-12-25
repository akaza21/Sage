use sage_acp_protocol::{
    contract::{BoundedVec, RequiredText, SafeText},
    intent::{ExternalId, NormalizedPayload, SafeResourceLocation, ToolCategory, ToolExecution},
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::{COMMAND_RESOURCE_LIMIT, LIMITS};

use sage_acp_core::{
    AdapterEvent, AdapterIdentity, AdapterRuntimeError, OpenReplies, OrAdapterError, ShownReply,
    ToolLedger,
};

#[path = "runtime_translate_diffs.rs"]
pub(super) mod diffs;
#[path = "runtime_translate_permission_text.rs"]
mod permission_text;
#[path = "runtime_translate_permissions.rs"]
pub(super) mod permissions;
#[path = "runtime_translate_progress.rs"]
mod progress;
#[path = "runtime_translate_subagents.rs"]
mod subagents;
#[path = "runtime_translate_turn.rs"]
pub(super) mod turn;

pub(in crate::sdk) use permission_text::select_allow_always_id;
use progress::{map_locations, turn_scoped_key};
pub(in crate::sdk) use turn::{auth_refusal_detail, conversation_missing};

pub(super) const MAX_TRACKED_TOOLS: usize = 1_024;

#[derive(Clone, Copy)]
pub(super) struct TurnIds<'a> {
    pub binding_digest: [u8; 32],
    pub runtime_epoch: sage_acp_protocol::contract::RuntimeEpoch,
    pub session_id: &'a sage_acp_protocol::contract::SageAgentSessionId,
    pub external_session_id: &'a ExternalId,
    pub turn: Option<(&'a ExternalId, &'a RequiredText<512>)>,
}

impl TurnIds<'_> {
    pub(super) fn reply(&self, reply: ShownReply) -> Result<AdapterEvent, AdapterRuntimeError> {
        Ok(AdapterEvent::Item {
            id: self.item_id(&reply.external_key)?,
            lifecycle: reply.lifecycle,
            tool_state: None,
            payload: reply.payload,
        })
    }

    pub(super) fn replies(
        &self,
        replies: Vec<ShownReply>,
    ) -> Result<Vec<AdapterEvent>, AdapterRuntimeError> {
        replies.into_iter().map(|reply| self.reply(reply)).collect()
    }

    pub(super) fn turn_id(&self) -> Result<AdapterIdentity, AdapterRuntimeError> {
        self.item_id(self.external_session_id)
    }

    pub(super) fn item_id(&self, key: &ExternalId) -> Result<AdapterIdentity, AdapterRuntimeError> {
        let (turn_id, client_message_id) = self.turn.or_frame()?;
        Ok(AdapterIdentity {
            binding_digest: self.binding_digest,
            runtime_epoch: self.runtime_epoch,
            session_id: self.session_id.clone(),
            external_id: key.clone(),
            turn_id: Some(turn_id.clone()),
            turn_client_message_id: Some(client_message_id.clone()),
        })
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

#[derive(Debug)]
pub(super) struct SdkTranslator {
    pub(super) turn_scope: Option<String>,
    pub(super) turn_running_emitted: bool,
    pub(super) tools: ToolLedger<TrackedTool>,
    pub(super) replies: OpenReplies,
    thought_block: usize,
    thought_tokens: Option<u32>,
    pub(super) compaction_count: usize,
    pub(super) context_window: Option<u64>,
    diffs: diffs::DiffStore,
    children: subagents::ChildTranslator,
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
            children: subagents::ChildTranslator::default(),
        }
    }
}

impl SdkTranslator {
    pub(super) fn begin_prompt(&mut self, scope: &str) {
        self.turn_scope = Some(scope.to_owned());
        self.turn_running_emitted = false;
        self.clear_turn_items();
    }

    pub(super) fn reject_prompt(&mut self) {
        self.turn_scope = None;
        self.turn_running_emitted = false;
        self.clear_turn_items();
    }

    pub(super) fn clear_turn_items(&mut self) {
        self.tools.clear();
        self.replies = OpenReplies::default();
        self.thought_block = 0;
        self.thought_tokens = None;
        self.compaction_count = 0;
        self.diffs.clear();
    }

    pub(super) fn tracked_item_count(&self) -> usize {
        self.tools.len() + self.replies.tracked()
    }

    pub(super) fn ensure_running(
        &mut self,
        identity: &TurnIds<'_>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        if !self.turn_running_emitted && identity.turn.is_some() {
            out.push(AdapterEvent::Turn {
                id: identity.turn_id()?,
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
        identity: &TurnIds<'_>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        self.ensure_running(identity, out)?;
        self.close_thought(identity, out)?;
        let raw_key = item_id.unwrap_or_else(|| "reply".to_owned());
        let key = turn_scoped_key(&raw_key, self.turn_scope.as_deref())?;
        self.push_reply_chunk(&key, &text, complete, false, identity, out)
    }

    fn thought_key(&self) -> Result<ExternalId, AdapterRuntimeError> {
        let base = if self.thought_block == 0 {
            "thought".to_owned()
        } else {
            format!("thought-{}", self.thought_block)
        };
        turn_scoped_key(&base, self.turn_scope.as_deref())
    }

    pub(super) fn translate_thought(
        &mut self,
        text: String,
        estimated_tokens: Option<u32>,
        identity: &TurnIds<'_>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        self.ensure_running(identity, out)?;
        if let Some(tokens) = estimated_tokens {
            self.thought_tokens = Some(self.thought_tokens.map_or(tokens, |prev| prev.max(tokens)));
        }
        let key = self.thought_key()?;
        self.push_reply_chunk(&key, &text, false, true, identity, out)
    }

    fn push_reply_chunk(
        &mut self,
        key: &ExternalId,
        chunk: &str,
        complete: bool,
        is_thought: bool,
        identity: &TurnIds<'_>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        if !self.replies.has_stream(key.as_str())
            && self.tracked_item_count() >= LIMITS.wire.items_per_turn as usize
        {
            return Err(AdapterRuntimeError::BatchCount);
        }
        if self.replies.room(key.as_str()) == 0 {
            return Ok(());
        }
        let superseded = self.replies.close_superseded(key.as_str(), |open| {
            matches!(open, NormalizedPayload::ThoughtSummary { .. }) == is_thought
        });
        if let Some(reply) = superseded {
            out.push(identity.reply(reply)?);
        }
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
        out.push(AdapterEvent::Item {
            id: identity.item_id(key)?,
            lifecycle: ItemLifecycle::Streaming,
            tool_state: None,
            payload,
        });
        Ok(())
    }

    pub(super) fn close_thought(
        &mut self,
        identity: &TurnIds<'_>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        let key = self.thought_key()?;
        self.thought_tokens = None;
        if let Some(reply) = self.replies.close(key.as_str()) {
            self.thought_block = self.thought_block.saturating_add(1);
            out.push(identity.reply(reply)?);
        }
        Ok(())
    }
}
