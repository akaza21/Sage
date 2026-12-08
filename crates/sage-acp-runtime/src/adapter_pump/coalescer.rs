use std::collections::HashMap;

use sage_acp_protocol::{
    intent::NormalizedPayload,
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::LIMITS;

use super::{
    error::AdapterPumpError,
    events::DurableAdapterEvent,
    payload::{finalize_event_payload, payload_encode},
};

pub(super) const FLUSH_INTERVAL_MILLIS: i64 = 50;
pub(super) const FLUSH_PAYLOAD_BYTES: usize = 4 * 1024;
const HIDDEN_FLUSH_INTERVAL_MILLIS: i64 = 750;
const HIDDEN_FLUSH_PAYLOAD_BYTES: usize = 32 * 1024;

fn flush_cadence(visible: bool) -> (i64, usize) {
    if visible {
        (FLUSH_INTERVAL_MILLIS, FLUSH_PAYLOAD_BYTES)
    } else {
        (HIDDEN_FLUSH_INTERVAL_MILLIS, HIDDEN_FLUSH_PAYLOAD_BYTES)
    }
}

fn event_chat_visible(event: &DurableAdapterEvent) -> bool {
    match event {
        DurableAdapterEvent::Item { scope, .. }
        | DurableAdapterEvent::UsageSnapshot { scope, .. }
        | DurableAdapterEvent::ChildThreadItem { scope, .. } => {
            sage_acp_core::visibility::is_chat_visible(scope.chat_id.as_str())
        }
        DurableAdapterEvent::Session { scope, .. } => {
            sage_acp_core::visibility::is_chat_visible(scope.chat_id.as_str())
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
}

struct PendingFact {
    fact: NormalizedFact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DeferredIngressState {
    Empty,
    Pending {
        deadline_millis: i64,
        retained_payload_bytes: usize,
    },
    FlushNeeded {
        deadline_millis: i64,
        retained_payload_bytes: usize,
    },
}

pub(super) struct PendingIngress {
    facts: Vec<PendingFact>,
    first_queued_millis: Option<i64>,
    retained_payload_bytes: usize,
    pending_delta_bytes: usize,
    actual_bytes: usize,
    committed_items: HashMap<String, CommittedItemSummary>,
}

impl PendingIngress {
    pub(super) fn new() -> Self {
        Self {
            facts: Vec::new(),
            first_queued_millis: None,
            retained_payload_bytes: 0,
            pending_delta_bytes: 0,
            actual_bytes: 0,
            committed_items: HashMap::new(),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.facts.is_empty()
    }

    fn effective_cadence(&self) -> (i64, usize) {
        let visible = self
            .facts
            .iter()
            .any(|pending| event_chat_visible(&pending.fact.event));
        flush_cadence(visible)
    }

    pub(super) fn deadline_millis(&self) -> Option<i64> {
        let first = self.first_queued_millis?;
        let (interval_millis, _) = self.effective_cadence();
        Some(first.saturating_add(interval_millis))
    }

    pub(super) fn state(&self, now_millis: i64) -> DeferredIngressState {
        let Some(first) = self.first_queued_millis else {
            return DeferredIngressState::Empty;
        };
        let (interval_millis, byte_threshold) = self.effective_cadence();
        let deadline_millis = first.saturating_add(interval_millis);
        if self.pending_delta_bytes >= byte_threshold || now_millis >= deadline_millis {
            DeferredIngressState::FlushNeeded {
                deadline_millis,
                retained_payload_bytes: self.retained_payload_bytes,
            }
        } else {
            DeferredIngressState::Pending {
                deadline_millis,
                retained_payload_bytes: self.retained_payload_bytes,
            }
        }
    }

    pub(super) fn would_exceed(&self, facts: &[NormalizedFact], source_bytes: usize) -> bool {
        let mut added_count = 0_usize;
        let mut payload = self.retained_payload_bytes;
        for fact in facts {
            let replaced = self.replaceable_index(&fact.event);
            if let Some(index) = replaced {
                payload = payload
                    .saturating_sub(self.facts[index].fact.payload_bytes)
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
        if facts.is_empty() {
            return Ok(());
        }
        if self.would_exceed(&facts, source_bytes) {
            return Err(AdapterPumpError::BatchCapacity);
        }
        let mut accepted_any = false;
        for mut fact in facts {
            if let Some(index) = self.replaceable_index(&fact.event) {
                let old = &mut self.facts[index];
                if same_item_state(&old.fact, &fact) {
                    continue;
                }
                let delta_bytes = fact.payload_bytes.abs_diff(old.fact.payload_bytes);
                self.pending_delta_bytes = self.pending_delta_bytes.saturating_add(delta_bytes);
                self.retained_payload_bytes = self
                    .retained_payload_bytes
                    .saturating_sub(old.fact.payload_bytes)
                    .saturating_add(fact.payload_bytes);
                old.fact = fact;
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
            self.facts.push(PendingFact { fact });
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
        let actual_bytes = self.actual_bytes;
        let mut facts = std::mem::take(&mut self.facts);
        self.first_queued_millis = None;
        self.retained_payload_bytes = 0;
        self.pending_delta_bytes = 0;
        self.actual_bytes = 0;
        let mut exact_batch_bytes = 0usize;
        for entry in &mut facts {
            let exact_bytes = match finalize_event_payload(&mut entry.fact.event)? {
                Some(bytes) => {
                    entry.fact.exact_payload_bytes = Some(bytes);
                    bytes
                }
                None => entry
                    .fact
                    .exact_payload_bytes
                    .unwrap_or(entry.fact.payload_bytes),
            };
            exact_batch_bytes = exact_batch_bytes.saturating_add(exact_bytes);
            if exact_batch_bytes > LIMITS.queues.journal_bytes_per_transaction as usize {
                return Err(AdapterPumpError::BatchCapacity);
            }
        }
        let max_tracked = LIMITS.wire.items_per_turn as usize;
        for entry in &facts {
            if let DurableAdapterEvent::Item {
                external_item_id,
                lifecycle,
                tool_state,
                payload,
                payload_digest,
                ..
            } = &entry.fact.event
                && !is_pair_anchor(payload)
                && (self.committed_items.len() < max_tracked
                    || self.committed_items.contains_key(external_item_id.as_str()))
            {
                self.committed_items.insert(
                    external_item_id.as_str().to_owned(),
                    CommittedItemSummary {
                        payload_bytes: entry.fact.payload_bytes,
                        payload_digest: payload_digest.clone(),
                        lifecycle: *lifecycle,
                        tool_state: *tool_state,
                    },
                );
            }
        }
        let mut events = Vec::new();
        events
            .try_reserve_exact(facts.len())
            .map_err(|_| AdapterPumpError::BatchCapacity)?;
        events.extend(facts.into_iter().map(|entry| entry.fact.event));
        Ok((events, actual_bytes))
    }

    pub(super) fn clear(&mut self) {
        self.facts.clear();
        self.first_queued_millis = None;
        self.retained_payload_bytes = 0;
        self.pending_delta_bytes = 0;
        self.actual_bytes = 0;
        self.committed_items.clear();
    }

    fn matches_committed_item(&self, fact: &mut NormalizedFact) -> Result<bool, AdapterPumpError> {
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
        let encoded = payload_encode(payload)?;
        *payload_digest = encoded.digest().to_owned();
        fact.exact_payload_bytes = Some(encoded.len());
        *encoded_payload = Some(encoded);
        Ok(prev.payload_digest == *payload_digest)
    }

    fn committed_item_delta(&self, fact: &NormalizedFact) -> usize {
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
        let external_item_id = match event {
            DurableAdapterEvent::Item {
                external_item_id,
                payload,
                ..
            } => {
                if is_pair_anchor(payload) {
                    return None;
                }
                external_item_id
            }
            DurableAdapterEvent::UsageSnapshot { scope, .. } => {
                return self.facts.iter().enumerate().rev().take_while(|(_, pending)| {
                    !matches!(&pending.fact.event, DurableAdapterEvent::Turn { .. })
                }).find_map(|(index, pending)| matches!(&pending.fact.event,
                    DurableAdapterEvent::UsageSnapshot { scope: candidate, .. }
                    if candidate.project_id == scope.project_id && candidate.chat_id == scope.chat_id
                        && candidate.session_id == scope.session_id && candidate.runtime_epoch == scope.runtime_epoch
                        && candidate.turn_id == scope.turn_id
                ).then_some(index));
            }
            DurableAdapterEvent::Session { event, .. } => {
                return self.facts.iter().rposition(|pending| {
                    matches!(&pending.fact.event, DurableAdapterEvent::Session {
                        event: candidate, ..
                    } if candidate.superseded_by(event))
                });
            }
            DurableAdapterEvent::ChildThreadItem { .. } => return None,
            _ => return None,
        };
        self.facts
            .iter()
            .enumerate()
            .rev()
            .take_while(|(_, pending)| {
                !matches!(&pending.fact.event, DurableAdapterEvent::Turn { .. })
            })
            .find_map(|(index, pending)| match &pending.fact.event {
                DurableAdapterEvent::Item {
                    external_item_id: candidate,
                    payload,
                    ..
                } if candidate == external_item_id && !is_pair_anchor(payload) => Some(index),
                _ => None,
            })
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
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::events::TurnScope;
    use super::*;
    use sage_acp_protocol::{
        contract::{
            RuntimeEpoch, SafeText, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId,
        },
        intent::ExternalId,
    };
    use sage_acp_store::EncodedItemPayload;

    fn text_fact(external_id: &str, text: &str, digest: &str) -> NormalizedFact {
        let payload = NormalizedPayload::Text {
            text: SafeText::new("text", text.to_owned()).unwrap(),
        };
        let bytes = text.len() + 32;
        NormalizedFact::new(
            DurableAdapterEvent::Item {
                scope: TurnScope {
                    project_id: SageProjectId::parse("p").unwrap(),
                    chat_id: SageChatId::parse("c").unwrap(),
                    session_id: SageAgentSessionId::parse("s").unwrap(),
                    runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                    turn_id: SageTurnId::parse("t").unwrap(),
                    binding_digest: "a".repeat(64),
                },
                external_item_id: ExternalId::new("item", external_id).unwrap(),
                lifecycle: ItemLifecycle::Streaming,
                tool_state: None,
                payload,
                payload_digest: digest.to_owned(),
                encoded_payload: None,
                now_millis: 100,
            },
            bytes,
        )
    }

    fn encoded_of(event: &DurableAdapterEvent) -> (&str, &EncodedItemPayload) {
        let DurableAdapterEvent::Item {
            payload_digest,
            encoded_payload: Some(encoded),
            ..
        } = event
        else {
            panic!("flushed item must carry its encoded payload");
        };
        (payload_digest, encoded)
    }

    #[test]
    fn flush_serializes_and_hashes_each_item_exactly_once() {
        use super::super::payload::{payload_hash_count, reset_payload_hash_count};
        reset_payload_hash_count();
        let mut pending = PendingIngress::new();
        let facts = (0..3)
            .map(|idx| text_fact(&format!("once-{idx}"), &format!("body {idx}"), ""))
            .collect();
        pending.push(facts, 64, 1_000).unwrap();
        assert_eq!(payload_hash_count(), 0);
        let (events, _) = pending.take().unwrap();
        assert_eq!(payload_hash_count(), 3);
        for event in &events {
            let (digest, encoded) = encoded_of(event);
            let DurableAdapterEvent::Item { payload, .. } = event else {
                unreachable!()
            };
            assert_eq!(digest, encoded.digest());
            assert_eq!(encoded.json(), serde_json::to_string(payload).unwrap());
        }

        reset_payload_hash_count();
        pending
            .push(vec![text_fact("once-0", "body X", "")], 64, 1_100)
            .unwrap();
        assert_eq!(payload_hash_count(), 1);
        let (events, _) = pending.take().unwrap();
        assert_eq!(events.len(), 1);
        let (digest, encoded) = encoded_of(&events[0]);
        assert_eq!(digest, encoded.digest());
        assert_eq!(payload_hash_count(), 1);

        reset_payload_hash_count();
        pending
            .push(vec![text_fact("once-0", "body X", "")], 64, 1_200)
            .unwrap();
        assert!(pending.is_empty());
        assert_eq!(payload_hash_count(), 1);
    }

    #[test]
    fn coalescer_counts_new_delta_bytes_not_full_snapshot_size_and_skips_unchanged() {
        let mut pending = PendingIngress::new();
        let initial = "x".repeat(8 * 1024);
        pending
            .push(vec![text_fact("msg-1", &initial, "d0")], 64, 1_000)
            .unwrap();
        assert!(matches!(
            pending.state(1_000),
            DeferredIngressState::FlushNeeded { .. }
        ));
        let (events, _) = pending.take().unwrap();
        assert_eq!(events.len(), 1);

        pending
            .push(vec![text_fact("msg-1", &initial, "d0")], 64, 1_005)
            .unwrap();
        assert!(pending.is_empty());

        let mut growing = initial;
        for step in 1..=20 {
            growing.push_str("12345678901234567890");
            pending
                .push(
                    vec![text_fact("msg-1", &growing, &format!("d{step}"))],
                    40,
                    1_000 + step,
                )
                .unwrap();
            assert!(
                matches!(
                    pending.state(1_000 + step),
                    DeferredIngressState::Pending { .. }
                ),
                "step {step} should stay Pending (only {} new bytes)",
                step * 20
            );
        }
        assert!(matches!(
            pending.state(1_051),
            DeferredIngressState::FlushNeeded { .. }
        ));
    }

    #[test]
    fn escape_heavy_update_with_matching_estimate_does_not_undercount_exact_batch_bytes() {
        let mut pending = PendingIngress::new();
        let plain = "a".repeat(120_000);
        let escaped = "\"".repeat(120_000);
        let item_count = 20;
        let initial_facts: Vec<_> = (0..item_count)
            .map(|idx| {
                let mut fact = text_fact(&format!("esc-{idx}"), &plain, "");
                fact.payload_bytes =
                    super::super::payload::payload_estimate_bytes(match &fact.event {
                        DurableAdapterEvent::Item { payload, .. } => payload,
                        _ => unreachable!(),
                    })
                    .unwrap();
                fact
            })
            .collect();
        pending.push(initial_facts, 128, 1_000).unwrap();
        let (committed, _) = pending.take().unwrap();
        assert_eq!(committed.len(), item_count);

        let updated_facts: Vec<_> = (0..item_count)
            .map(|idx| {
                let mut fact = text_fact(&format!("esc-{idx}"), &escaped, "");
                fact.payload_bytes =
                    super::super::payload::payload_estimate_bytes(match &fact.event {
                        DurableAdapterEvent::Item { payload, .. } => payload,
                        _ => unreachable!(),
                    })
                    .unwrap();
                fact
            })
            .collect();
        pending.push(updated_facts, 128, 1_010).unwrap();
        assert!(matches!(
            pending.take(),
            Err(AdapterPumpError::BatchCapacity)
        ));
    }
}
