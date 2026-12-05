use std::collections::HashMap;

use super::*;

pub(super) const FLUSH_INTERVAL_MILLIS: i64 = 50;
pub(super) const FLUSH_PAYLOAD_BYTES: usize = 4 * 1024;

struct CommittedItemSummary {
    payload_bytes: usize,
    payload_digest: String,
    lifecycle: ItemLifecycle,
    tool_state: Option<ToolState>,
}

pub(super) struct NormalizedFact {
    pub event: DurableAdapterEvent,
    pub payload_bytes: usize,
}

impl NormalizedFact {
    pub(super) fn new(event: DurableAdapterEvent, payload_bytes: usize) -> Self {
        Self {
            event,
            payload_bytes,
        }
    }
}

struct PendingFact {
    fact: NormalizedFact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeferredIngressState {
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
    deadline_millis: Option<i64>,
    retained_payload_bytes: usize,
    pending_delta_bytes: usize,
    actual_bytes: usize,
    committed_items: HashMap<String, CommittedItemSummary>,
}

impl PendingIngress {
    pub(super) fn new() -> Self {
        Self {
            facts: Vec::new(),
            deadline_millis: None,
            retained_payload_bytes: 0,
            pending_delta_bytes: 0,
            actual_bytes: 0,
            committed_items: HashMap::new(),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.facts.is_empty()
    }

    pub(super) fn deadline_millis(&self) -> Option<i64> {
        self.deadline_millis
    }

    pub(super) fn state(&self, now_millis: i64) -> DeferredIngressState {
        let Some(deadline_millis) = self.deadline_millis else {
            return DeferredIngressState::Empty;
        };
        if self.pending_delta_bytes >= FLUSH_PAYLOAD_BYTES || now_millis >= deadline_millis {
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
        for fact in facts {
            if let Some(index) = self.replaceable_index(&fact.event) {
                let old = &mut self.facts[index];
                if same_item_state(&old.fact.event, &fact.event) {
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
            if self.matches_committed_item(&fact.event) {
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
            if self.deadline_millis.is_none() {
                self.deadline_millis = Some(now_millis.saturating_add(FLUSH_INTERVAL_MILLIS));
            }
            self.actual_bytes += source_bytes;
        }
        Ok(())
    }

    pub(super) fn take(&mut self) -> Result<(Vec<DurableAdapterEvent>, usize), AdapterPumpError> {
        let actual_bytes = self.actual_bytes;
        let facts = std::mem::take(&mut self.facts);
        self.deadline_millis = None;
        self.retained_payload_bytes = 0;
        self.pending_delta_bytes = 0;
        self.actual_bytes = 0;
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
        self.deadline_millis = None;
        self.retained_payload_bytes = 0;
        self.pending_delta_bytes = 0;
        self.actual_bytes = 0;
        self.committed_items.clear();
    }

    fn matches_committed_item(&self, event: &DurableAdapterEvent) -> bool {
        let DurableAdapterEvent::Item {
            external_item_id,
            lifecycle,
            tool_state,
            payload,
            payload_digest,
            ..
        } = event
        else {
            return false;
        };
        if is_pair_anchor(payload) || lifecycle.is_terminal() {
            return false;
        }
        self.committed_items
            .get(external_item_id.as_str())
            .is_some_and(|prev| {
                prev.payload_digest == *payload_digest
                    && prev.lifecycle == *lifecycle
                    && prev.tool_state == *tool_state
            })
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
            // A later title, model or activity state supersedes a pending one,
            // so a burst of progress updates retains one fact per activity.
            DurableAdapterEvent::Session { event, .. } => {
                return self.facts.iter().rposition(|pending| {
                    matches!(&pending.fact.event, DurableAdapterEvent::Session {
                        event: candidate, ..
                    } if candidate.superseded_by(event))
                });
            }
            // Child identity is an immutable fact. A later ordinary Item
            // update with the same external key must not replace it.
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

fn same_item_state(left: &DurableAdapterEvent, right: &DurableAdapterEvent) -> bool {
    match (left, right) {
        (
            DurableAdapterEvent::Item {
                lifecycle: left_lifecycle,
                tool_state: left_tool,
                payload_digest: left_digest,
                ..
            },
            DurableAdapterEvent::Item {
                lifecycle: right_lifecycle,
                tool_state: right_tool,
                payload_digest: right_digest,
                ..
            },
        ) => {
            left_lifecycle == right_lifecycle
                && left_tool == right_tool
                && left_digest == right_digest
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sage_acp_protocol::contract::SafeText;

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
                now_millis: 100,
            },
            bytes,
        )
    }

    #[test]
    fn coalescer_counts_new_delta_bytes_not_full_snapshot_size_and_skips_unchanged() {
        let mut pending = PendingIngress::new();
        // Initial 8 KiB snapshot exceeds FLUSH_PAYLOAD_BYTES and flushes.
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

        // Identical repeat snapshot after flush is skipped completely (0 pending).
        pending
            .push(vec![text_fact("msg-1", &initial, "d0")], 64, 1_005)
            .unwrap();
        assert!(pending.is_empty());

        // Subsequent 20-byte streaming deltas on the 8 KiB reply must stay Pending
        // until 50 ms deadline or 4 KiB of NEW delta bytes (<= 20 txns/s).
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
        // At deadline (+50ms from first accepted delta at 1001 -> 1051) it flushes.
        assert!(matches!(
            pending.state(1_051),
            DeferredIngressState::FlushNeeded { .. }
        ));
    }
}
