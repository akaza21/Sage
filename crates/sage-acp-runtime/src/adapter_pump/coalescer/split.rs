use sage_acp_protocol::intent::NormalizedPayload;
use sage_core::limits::LIMITS;

use super::{CommittedItemSummary, PendingIngress, is_pair_anchor};
use crate::adapter_pump::{
    error::AdapterPumpError, events::DurableAdapterEvent, payload::finalize_event_payload,
};

/// Conservative batch header overhead matching `adapter_store_journal::command::preflight`.
const BATCH_HEADER_OVERHEAD_BYTES: usize = 4 * 1024;
/// Conservative per-fact retained overhead covering `AdapterInboundEvent` size,
/// scope strings, item ids, and digest fields in `command::preflight`.
const PER_FACT_OVERHEAD_BYTES: usize =
    std::mem::size_of::<sage_acp_store::AdapterInboundEvent>() + 1_024;

/// Finalizes queued facts in place and splits off the maximal bounded prefix
/// fitting within `LIMITS.queues.journal_bytes_per_transaction` (4 MiB) and
/// `LIMITS.queues.journal_facts_per_transaction` (128).
///
/// Adjacent `FileChangeDiff { pair_available: true }` + `FilePair` pairs are
/// treated as an indivisible unit so a split never orphans a pair. Any
/// remaining tail stays queued in `pending` for the caller's next flush.
pub(super) fn take_bounded_chunk(
    pending: &mut PendingIngress,
) -> Result<(Vec<DurableAdapterEvent>, usize), AdapterPumpError> {
    if pending.facts.is_empty() {
        let actual = pending.actual_bytes;
        pending.first_queued_millis = None;
        pending.retained_payload_bytes = 0;
        pending.pending_delta_bytes = 0;
        pending.actual_bytes = 0;
        return Ok((Vec::new(), actual));
    }

    let max_bytes = LIMITS.queues.journal_bytes_per_transaction as usize;
    let max_facts = LIMITS.queues.journal_facts_per_transaction as usize;
    let total_len = pending.facts.len();

    let mut running_bytes = BATCH_HEADER_OVERHEAD_BYTES;
    let mut split_at = 0_usize;
    let mut index = 0_usize;

    while index < total_len {
        let unit_len = if index + 1 < total_len
            && is_pair_with_followup(
                &pending.facts[index].fact.event,
                &pending.facts[index + 1].fact.event,
            ) {
            2
        } else {
            1
        };

        let mut unit_cost = 0_usize;
        for entry in &mut pending.facts[index..index + unit_len] {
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
            unit_cost = unit_cost
                .saturating_add(exact_bytes)
                .saturating_add(PER_FACT_OVERHEAD_BYTES);
        }

        let next_bytes = running_bytes.saturating_add(unit_cost);
        let next_count = split_at.saturating_add(unit_len);
        if split_at > 0 && (next_count > max_facts || next_bytes > max_bytes) {
            break;
        }
        if split_at == 0 && next_bytes > max_bytes {
            return Err(AdapterPumpError::BatchCapacity);
        }

        running_bytes = next_bytes;
        split_at = next_count;
        index += unit_len;
    }

    let head: Vec<_> = pending.facts.drain(..split_at).collect();
    let head_actual_bytes = if pending.facts.is_empty() {
        let actual = pending.actual_bytes;
        pending.first_queued_millis = None;
        pending.retained_payload_bytes = 0;
        pending.pending_delta_bytes = 0;
        pending.actual_bytes = 0;
        actual
    } else {
        let total_actual = pending.actual_bytes;
        let head_actual = if total_actual <= 1 {
            total_actual
        } else {
            let share =
                (total_actual as u128).saturating_mul(split_at as u128) / (total_len as u128);
            (share as usize).clamp(1, total_actual - 1)
        };
        pending.actual_bytes = total_actual.saturating_sub(head_actual).max(1);
        pending.retained_payload_bytes = pending
            .facts
            .iter()
            .map(|entry| {
                entry
                    .fact
                    .exact_payload_bytes
                    .unwrap_or(entry.fact.payload_bytes)
            })
            .sum();
        pending.pending_delta_bytes = pending.retained_payload_bytes;
        head_actual
    };

    let max_tracked = LIMITS.wire.items_per_turn as usize;
    for entry in &head {
        if let DurableAdapterEvent::Item {
            external_item_id,
            lifecycle,
            tool_state,
            payload,
            payload_digest,
            ..
        } = &entry.fact.event
            && !is_pair_anchor(payload)
            && (pending.committed_items.len() < max_tracked
                || pending
                    .committed_items
                    .contains_key(external_item_id.as_str()))
        {
            pending.committed_items.insert(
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
        .try_reserve_exact(head.len())
        .map_err(|_| AdapterPumpError::BatchCapacity)?;
    events.extend(head.into_iter().map(|entry| entry.fact.event));
    Ok((events, head_actual_bytes))
}

fn is_pair_with_followup(first: &DurableAdapterEvent, second: &DurableAdapterEvent) -> bool {
    matches!(
        first,
        DurableAdapterEvent::Item {
            payload: NormalizedPayload::FileChangeDiff {
                pair_available: true,
                ..
            },
            ..
        }
    ) && matches!(second, DurableAdapterEvent::FilePair { .. })
}
