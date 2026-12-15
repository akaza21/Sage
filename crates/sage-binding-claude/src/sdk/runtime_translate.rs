use std::collections::BTreeMap;

use sage_acp_protocol::{
    contract::{BoundedVec, RequiredText, SafeText},
    intent::{ExternalId, NormalizedPayload, SafeResourceLocation, ToolCategory, ToolExecution},
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::{COMMAND_RESOURCE_LIMIT, LIMITS};

use sage_acp_core::{AdapterEvent, AdapterIdentity, AdapterRuntimeError, ReplyStream, ToolLedger};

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
pub(in crate::sdk) use turn::auth_refusal_detail;

pub(super) const MAX_TRACKED_TOOLS: usize = 1_024;
const MAX_OPEN_PLANS_AT_END: usize = 4;

#[derive(Clone, Copy)]
pub(super) struct TurnIds<'a> {
    pub binding_digest: [u8; 32],
    pub runtime_epoch: sage_acp_protocol::contract::RuntimeEpoch,
    pub session_id: &'a sage_acp_protocol::contract::SageAgentSessionId,
    pub external_session_id: &'a ExternalId,
    pub turn: Option<(&'a ExternalId, &'a RequiredText<512>)>,
}

impl TurnIds<'_> {
    pub(super) fn turn_id(&self) -> Result<AdapterIdentity, AdapterRuntimeError> {
        let (turn_id, client_message_id) = self.turn.ok_or(AdapterRuntimeError::Frame)?;
        Ok(AdapterIdentity {
            binding_digest: self.binding_digest,
            runtime_epoch: self.runtime_epoch,
            session_id: self.session_id.clone(),
            external_id: self.external_session_id.clone(),
            turn_id: Some(turn_id.clone()),
            turn_client_message_id: Some(client_message_id.clone()),
        })
    }

    pub(super) fn item_id(&self, key: &ExternalId) -> Result<AdapterIdentity, AdapterRuntimeError> {
        let (turn_id, client_message_id) = self.turn.ok_or(AdapterRuntimeError::Frame)?;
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
    text_snapshots: BTreeMap<String, ReplyStream>,
    text_bytes: usize,
    pub(super) open_items: BTreeMap<String, (ExternalId, NormalizedPayload)>,
    thought_block: usize,
    thought_tokens: Option<u32>,
    thought_started_at: Option<std::time::Instant>,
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
            text_snapshots: BTreeMap::new(),
            text_bytes: 0,
            open_items: BTreeMap::new(),
            thought_block: 0,
            thought_tokens: None,
            thought_started_at: None,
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
        self.text_snapshots.clear();
        self.text_bytes = 0;
        self.open_items.clear();
        self.thought_block = 0;
        self.thought_tokens = None;
        self.thought_started_at = None;
        self.compaction_count = 0;
        self.diffs.clear();
    }

    pub(super) fn tracked_item_count(&self) -> usize {
        self.tools.len() + self.text_snapshots.len() + self.open_plan_count()
    }

    fn open_plan_count(&self) -> usize {
        self.open_items
            .values()
            .filter(|(_, p)| matches!(p, NormalizedPayload::PlanEntries { .. }))
            .count()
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
        self.thought_started_at
            .get_or_insert_with(std::time::Instant::now);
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
        if !self.text_snapshots.contains_key(key.as_str())
            && self.tracked_item_count() >= LIMITS.wire.items_per_turn as usize
        {
            return Err(AdapterRuntimeError::BatchCount);
        }
        let current = self
            .text_snapshots
            .get(key.as_str())
            .map_or(0, ReplyStream::len);
        let item_limit = LIMITS.wire.normalized_item_bytes as usize;
        let turn_limit = LIMITS.wire.item_bytes_per_turn as usize;
        let max_add = item_limit
            .saturating_sub(current)
            .min(turn_limit.saturating_sub(self.text_bytes));
        if max_add == 0 {
            return Ok(());
        }
        let mut end = max_add.min(chunk.len());
        while end > 0 && !chunk.is_char_boundary(end) {
            end -= 1;
        }
        let clipped_chunk = &chunk[..end];
        let aggregate = self.text_bytes.saturating_add(clipped_chunk.len());
        self.close_superseded_text(key.as_str(), is_thought, identity, out)?;
        let snapshot = self
            .text_snapshots
            .entry(key.as_str().to_owned())
            .or_default();
        if snapshot.push(clipped_chunk).is_err() {
            return Ok(());
        }
        self.text_bytes = aggregate;
        let shown = if complete {
            snapshot.finished()
        } else {
            snapshot.streaming()
        };
        let safe = SafeText::new("text", shown).map_err(|_| AdapterRuntimeError::Frame)?;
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
        self.open_items
            .insert(key.as_str().to_owned(), (key.clone(), payload.clone()));
        out.push(AdapterEvent::Item {
            id: identity.item_id(key)?,
            lifecycle: ItemLifecycle::Streaming,
            tool_state: None,
            payload,
        });
        Ok(())
    }

    fn close_superseded_text(
        &mut self,
        active_key: &str,
        is_thought: bool,
        identity: &TurnIds<'_>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        let superseded = self
            .open_items
            .iter()
            .find(|(k, (_, payload))| {
                k.as_str() != active_key
                    && matches!(
                        (is_thought, payload),
                        (true, NormalizedPayload::ThoughtSummary { .. })
                            | (false, NormalizedPayload::Text { .. })
                    )
            })
            .map(|(k, _)| k.clone());
        if let Some(old_key) = superseded
            && let Some((ext_key, payload)) = self.open_items.remove(&old_key)
        {
            out.push(self.whole_item(ext_key, payload, ItemLifecycle::Completed, identity)?);
        }
        Ok(())
    }

    fn stamp_thought_duration(&mut self, payload: &mut NormalizedPayload) {
        if let NormalizedPayload::ThoughtSummary { duration_ms, .. } = payload
            && duration_ms.is_none()
        {
            *duration_ms = self
                .thought_started_at
                .take()
                .map(|t| u64::try_from(t.elapsed().as_millis()).unwrap_or(u64::MAX));
        }
    }

    pub(super) fn close_thought(
        &mut self,
        identity: &TurnIds<'_>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        let key = self.thought_key()?;
        self.thought_tokens = None;
        if let Some((ext_key, mut payload)) = self.open_items.remove(key.as_str()) {
            self.stamp_thought_duration(&mut payload);
            self.thought_block = self.thought_block.saturating_add(1);
            out.push(self.whole_item(ext_key, payload, ItemLifecycle::Completed, identity)?);
        } else {
            self.thought_started_at = None;
        }
        Ok(())
    }

    pub(super) fn unfinished_replies(
        &mut self,
        identity: &TurnIds<'_>,
    ) -> Result<Vec<AdapterEvent>, AdapterRuntimeError> {
        let mut out = Vec::new();
        self.close_open_items(false, identity, &mut out)?;
        Ok(out)
    }

    pub(super) fn flush_open_streams_before_tool(
        &mut self,
        identity: &TurnIds<'_>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        let open: Vec<_> = self
            .open_items
            .values()
            .filter(|(k, _)| self.text_snapshots.contains_key(k.as_str()))
            .cloned()
            .collect();
        for (ext_key, shown) in open {
            let whole =
                self.whole_item(ext_key, shown.clone(), ItemLifecycle::Streaming, identity)?;
            if matches!(&whole, AdapterEvent::Item { payload, .. } if *payload != shown) {
                out.push(whole);
            }
        }
        Ok(())
    }

    pub(super) fn close_open_items(
        &mut self,
        delivered: bool,
        identity: &TurnIds<'_>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        let open = std::mem::take(&mut self.open_items);
        let mut plans = 0usize;
        for (ext_key, payload) in open.into_values() {
            if matches!(payload, NormalizedPayload::PlanEntries { .. }) {
                plans += 1;
                if plans > MAX_OPEN_PLANS_AT_END {
                    continue;
                }
            }
            if delivered {
                let mut payload = payload;
                self.stamp_thought_duration(&mut payload);
                out.push(self.whole_item(ext_key, payload, ItemLifecycle::Completed, identity)?);
            } else if self.text_snapshots.contains_key(ext_key.as_str()) {
                out.push(self.whole_item(ext_key, payload, ItemLifecycle::Streaming, identity)?);
            }
        }
        Ok(())
    }

    fn whole_item(
        &mut self,
        external_key: ExternalId,
        payload: NormalizedPayload,
        lifecycle: ItemLifecycle,
        identity: &TurnIds<'_>,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let finished = self
            .text_snapshots
            .get_mut(external_key.as_str())
            .map(ReplyStream::finished)
            .and_then(|text| SafeText::new("text", text).ok());
        let payload = match (payload, finished) {
            (NormalizedPayload::Text { phase, .. }, Some(text)) => {
                NormalizedPayload::Text { text, phase }
            }
            (
                NormalizedPayload::ThoughtSummary {
                    duration_ms,
                    estimated_tokens,
                    ..
                },
                Some(summary),
            ) => NormalizedPayload::ThoughtSummary {
                summary,
                duration_ms,
                estimated_tokens,
            },
            (payload, _) => payload,
        };
        Ok(AdapterEvent::Item {
            id: identity.item_id(&external_key)?,
            lifecycle,
            tool_state: None,
            payload,
        })
    }
}
