use std::collections::HashMap;

use sage_acp_protocol::{
    intent::NormalizedPayload,
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::LIMITS;

mod child;
mod split;

pub(crate) use child::prepare_child_replacement;
use child::{
    CommittedChildSummary, committed_child_delta, matches_committed_child,
    record_committed_children, replaceable_child_index,
};

use super::{
    error::AdapterPumpError, events::DurableAdapterEvent,
    payload_degrade::encode_observation_or_degrade,
};

pub(super) const FLUSH_INTERVAL_MILLIS: i64 = 50;
pub(super) const TOOL_OUTPUT_FLUSH_INTERVAL_MILLIS: i64 = 250;
pub(super) const FLUSH_PAYLOAD_BYTES: usize = 4 * 1024;
const TOOL_OUTPUT_FLUSH_PAYLOAD_BYTES: usize = 32 * 1024;
const HIDDEN_FLUSH_INTERVAL_MILLIS: i64 = 750;
const HIDDEN_FLUSH_PAYLOAD_BYTES: usize = 32 * 1024;

fn flush_cadence(visible: bool, tool_output_only: bool) -> (i64, usize) {
    if !visible {
        (HIDDEN_FLUSH_INTERVAL_MILLIS, HIDDEN_FLUSH_PAYLOAD_BYTES)
    } else if tool_output_only {
        (
            TOOL_OUTPUT_FLUSH_INTERVAL_MILLIS,
            TOOL_OUTPUT_FLUSH_PAYLOAD_BYTES,
        )
    } else {
        (FLUSH_INTERVAL_MILLIS, FLUSH_PAYLOAD_BYTES)
    }
}

fn is_streaming_tool_update(fact: &NormalizedFact) -> bool {
    matches!(
        &fact.event,
        DurableAdapterEvent::Item {
            lifecycle: ItemLifecycle::Streaming,
            payload: NormalizedPayload::ToolCall { .. },
            ..
        }
    )
}

fn event_chat_visible(event: &DurableAdapterEvent) -> bool {
    match event {
        DurableAdapterEvent::Item { scope, .. }
        | DurableAdapterEvent::UsageSnapshot { scope, .. }
        | DurableAdapterEvent::ChildThreadItem { scope, .. }
        | DurableAdapterEvent::ChildLiveItem { scope, .. }
        | DurableAdapterEvent::ChildTurnStatus { scope, .. } => {
            sage_acp_core::visibility::is_chat_visible(scope.owner.chat_id.as_str())
        }
        DurableAdapterEvent::Session { scope, .. } => {
            sage_acp_core::visibility::is_chat_visible(scope.owner.chat_id.as_str())
        }
        _ => true,
    }
}

struct CommittedItemSummary {
    payload_bytes: usize,
    payload_digest: String,
    lifecycle: ItemLifecycle,
    tool_state: Option<ToolState>,
}

pub(super) struct NormalizedFact {
    pub event: DurableAdapterEvent,
    pub payload_bytes: usize,
    pub exact_payload_bytes: Option<usize>,
}

impl NormalizedFact {
    pub(super) fn new(event: DurableAdapterEvent, payload_bytes: usize) -> Self {
        Self {
            event,
            payload_bytes,
            exact_payload_bytes: None,
        }
    }

    fn bytes(&self) -> usize {
        self.exact_payload_bytes.unwrap_or(self.payload_bytes)
    }
}

#[derive(Default)]
pub(super) struct PendingIngress {
    facts: Vec<NormalizedFact>,
    first_queued_millis: Option<i64>,
    retained_payload_bytes: usize,
    pending_delta_bytes: usize,
    actual_bytes: usize,
    committed_items: HashMap<String, CommittedItemSummary>,
    committed_child_items: HashMap<(String, String, String), CommittedChildSummary>,
}

impl PendingIngress {
    pub(super) fn is_empty(&self) -> bool {
        self.facts.is_empty()
    }

    fn effective_cadence(&self) -> (i64, usize) {
        let visible = self
            .facts
            .iter()
            .any(|fact| event_chat_visible(&fact.event));
        let tool_output_only =
            !self.facts.is_empty() && self.facts.iter().all(is_streaming_tool_update);
        flush_cadence(visible, tool_output_only)
    }

    pub(super) fn deadline_millis(&self) -> Option<i64> {
        let (interval_millis, _) = self.effective_cadence();
        Some(self.first_queued_millis?.saturating_add(interval_millis))
    }

    pub(super) fn flush_needed(&self, now_millis: i64) -> bool {
        let (_, byte_threshold) = self.effective_cadence();
        self.deadline_millis()
            .is_some_and(|deadline| now_millis >= deadline)
            || (self.first_queued_millis.is_some() && self.pending_delta_bytes >= byte_threshold)
    }

    pub(super) fn would_exceed(&self, facts: &[NormalizedFact], source_bytes: usize) -> bool {
        let mut added_count = 0_usize;
        let mut payload = self.retained_payload_bytes;
        for fact in facts {
            let replaced = self.replaceable_index(&fact.event);
            if let Some(index) = replaced {
                payload = payload
                    .saturating_sub(self.facts[index].payload_bytes)
                    .saturating_add(fact.payload_bytes);
            } else {
                added_count = added_count.saturating_add(1);
                payload = payload.saturating_add(fact.payload_bytes);
            }
        }
        let actual = self.actual_bytes.saturating_add(source_bytes);
        self.facts.len().saturating_add(added_count)
            > LIMITS.queues.journal_facts_per_transaction as usize
            || payload > LIMITS.queues.journal_bytes_per_transaction as usize
            || actual > LIMITS.queues.journal_bytes_per_transaction as usize
    }

    pub(super) fn push(
        &mut self,
        facts: Vec<NormalizedFact>,
        source_bytes: usize,
        now_millis: i64,
    ) -> Result<(), AdapterPumpError> {
        if self.would_exceed(&facts, source_bytes) {
            return Err(AdapterPumpError::BatchCapacity);
        }
        let mut accepted_any = false;
        for mut fact in facts {
            if let Some(index) = self.replaceable_index(&fact.event) {
                let old = &mut self.facts[index];
                if !prepare_child_replacement(&mut old.event, &mut fact.event) {
                    continue;
                }
                if same_item_state(old, &fact) {
                    continue;
                }
                let delta_bytes = fact.payload_bytes.abs_diff(old.payload_bytes);
                self.pending_delta_bytes = self.pending_delta_bytes.saturating_add(delta_bytes);
                self.retained_payload_bytes = self
                    .retained_payload_bytes
                    .saturating_sub(old.payload_bytes)
                    .saturating_add(fact.payload_bytes);
                *old = fact;
                accepted_any = true;
                continue;
            }
            if self.matches_committed_item(&mut fact)? {
                continue;
            }
            self.facts
                .try_reserve_exact(1)
                .map_err(|_| AdapterPumpError::BatchCapacity)?;
            let delta_bytes = self.committed_item_delta(&fact);
            self.pending_delta_bytes = self.pending_delta_bytes.saturating_add(delta_bytes);
            self.retained_payload_bytes += fact.payload_bytes;
            self.facts.push(fact);
            accepted_any = true;
        }
        if accepted_any {
            if self.first_queued_millis.is_none() {
                self.first_queued_millis = Some(now_millis);
            }
            self.actual_bytes += source_bytes;
        }
        Ok(())
    }

    pub(super) fn take(&mut self) -> Result<(Vec<DurableAdapterEvent>, usize), AdapterPumpError> {
        let has_child = self
            .facts
            .iter()
            .any(|fact| matches!(fact.event, DurableAdapterEvent::ChildLiveItem { .. }));
        let child_bytes: Vec<usize> = if has_child {
            self.facts.iter().map(|fact| fact.payload_bytes).collect()
        } else {
            Vec::new()
        };
        let (events, actual_bytes) = split::take_bounded_chunk(self)?;
        if has_child {
            record_committed_children(&mut self.committed_child_items, &events, &child_bytes);
        }
        Ok((events, actual_bytes))
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    fn matches_committed_item(&self, fact: &mut NormalizedFact) -> Result<bool, AdapterPumpError> {
        if matches_committed_child(&self.committed_child_items, &fact.event) {
            return Ok(true);
        }
        let DurableAdapterEvent::Item {
            external_item_id,
            lifecycle,
            tool_state,
            payload,
            payload_digest,
            encoded_payload,
            ..
        } = &mut fact.event
        else {
            return Ok(false);
        };
        if is_pair_anchor(payload) || lifecycle.is_terminal() {
            return Ok(false);
        }
        let Some(prev) = self.committed_items.get(external_item_id.as_str()) else {
            return Ok(false);
        };
        if prev.lifecycle != *lifecycle || prev.tool_state != *tool_state {
            return Ok(false);
        }
        if !payload_digest.is_empty() {
            return Ok(prev.payload_digest == *payload_digest);
        }
        if prev.payload_bytes != fact.payload_bytes {
            return Ok(false);
        }
        let encoded = encode_observation_or_degrade(payload)?;
        *payload_digest = encoded.digest().to_owned();
        fact.exact_payload_bytes = Some(encoded.len());
        *encoded_payload = Some(encoded);
        Ok(prev.payload_digest == *payload_digest)
    }

    fn committed_item_delta(&self, fact: &NormalizedFact) -> usize {
        if let Some(delta) =
            committed_child_delta(&self.committed_child_items, &fact.event, fact.payload_bytes)
        {
            return delta;
        }
        if let DurableAdapterEvent::Item {
            external_item_id,
            payload,
            ..
        } = &fact.event
            && !is_pair_anchor(payload)
            && let Some(prev) = self.committed_items.get(external_item_id.as_str())
        {
            return fact.payload_bytes.abs_diff(prev.payload_bytes);
        }
        fact.payload_bytes
    }

    fn replaceable_index(&self, event: &DurableAdapterEvent) -> Option<usize> {
        let queued = self.facts.iter().enumerate().rev();
        let mut same_turn = queued
            .clone()
            .take_while(|(_, fact)| !matches!(fact.event, DurableAdapterEvent::Turn { .. }));
        match event {
            DurableAdapterEvent::Item {
                external_item_id,
                payload,
                ..
            } if !is_pair_anchor(payload) => same_turn
                .find(|(_, fact)| {
                    matches!(&fact.event, DurableAdapterEvent::Item {
                        external_item_id: candidate, payload, ..
                    } if candidate == external_item_id && !is_pair_anchor(payload))
                })
                .map(|(index, _)| index),
            DurableAdapterEvent::ChildLiveItem {
                child_thread_id,
                child_turn_id,
                item_id,
                ..
            } => replaceable_child_index(
                same_turn.map(|(index, fact)| (index, &fact.event)),
                child_thread_id.as_str(),
                child_turn_id.as_str(),
                item_id.as_str(),
            ),
            DurableAdapterEvent::UsageSnapshot { scope, .. } => same_turn
                .find(|(_, fact)| {
                    matches!(&fact.event, DurableAdapterEvent::UsageSnapshot {
                        scope: candidate, ..
                    } if candidate.owner == scope.owner && candidate.turn_id == scope.turn_id)
                })
                .map(|(index, _)| index),
            DurableAdapterEvent::Session { event, .. } => queued
                .clone()
                .find(|(_, fact)| {
                    matches!(&fact.event, DurableAdapterEvent::Session {
                        event: candidate, ..
                    } if candidate.superseded_by(event))
                })
                .map(|(index, _)| index),
            _ => None,
        }
    }
}

fn is_pair_anchor(payload: &NormalizedPayload) -> bool {
    matches!(payload, NormalizedPayload::FileChangeDiff { .. })
}

fn same_item_state(left: &NormalizedFact, right: &NormalizedFact) -> bool {
    match (&left.event, &right.event) {
        (
            DurableAdapterEvent::Item {
                lifecycle: left_lifecycle,
                tool_state: left_tool,
                payload: left_payload,
                payload_digest: left_digest,
                ..
            },
            DurableAdapterEvent::Item {
                lifecycle: right_lifecycle,
                tool_state: right_tool,
                payload: right_payload,
                payload_digest: right_digest,
                ..
            },
        ) => {
            if left_lifecycle != right_lifecycle || left_tool != right_tool {
                return false;
            }
            if !left_digest.is_empty() && !right_digest.is_empty() {
                return left_digest == right_digest;
            }
            left.payload_bytes == right.payload_bytes && left_payload == right_payload
        }
        (
            DurableAdapterEvent::ChildLiveItem {
                role: left_role,
                lifecycle: left_lifecycle,
                tool_state: left_tool,
                payload: left_payload,
                payload_digest: left_digest,
                ..
            },
            DurableAdapterEvent::ChildLiveItem {
                role: right_role,
                lifecycle: right_lifecycle,
                tool_state: right_tool,
                payload: right_payload,
                payload_digest: right_digest,
                ..
            },
        ) => {
            if left_role != right_role
                || left_lifecycle != right_lifecycle
                || left_tool != right_tool
            {
                return false;
            }
            if !left_digest.is_empty() && !right_digest.is_empty() {
                return left_digest == right_digest;
            }
            left.payload_bytes == right.payload_bytes && left_payload == right_payload
        }
        _ => false,
    }
}
