use sage_acp_core::{AdapterEgress, AdapterEvent, BATCH_REPLY_EGRESS_BYTES};
use sage_acp_protocol::intent::{ExternalId, FileChangeFacts, NormalizedPayload};
use sage_core::limits::{DIFF_PAIR_BYTES_MAX, DIFF_SIDE_BYTES_MAX, LIMITS};

use super::super::{
    coalescer::NormalizedFact, error::AdapterPumpError, events::DurableAdapterEvent,
    payload::payload_estimate_bytes,
};

pub(crate) fn file_pair_exceeds_diff_caps(old_text: &str, new_text: &str) -> bool {
    old_text.len() > DIFF_SIDE_BYTES_MAX
        || new_text.len() > DIFF_SIDE_BYTES_MAX
        || old_text.len().saturating_add(new_text.len()) > DIFF_PAIR_BYTES_MAX
}

pub(crate) fn downgrade_preceding_file_change(
    facts: &mut [NormalizedFact],
    external_item_id: &ExternalId,
) -> bool {
    let Some(last) = facts.last_mut() else {
        return false;
    };
    let DurableAdapterEvent::Item {
        external_item_id: prev_id,
        payload,
        payload_digest,
        encoded_payload,
        ..
    } = &mut last.event
    else {
        return false;
    };
    if prev_id != external_item_id {
        return false;
    }
    let NormalizedPayload::FileChangeDiff {
        resource,
        summary,
        additions,
        deletions,
        pair_available: true,
        operation,
        ..
    } = payload
    else {
        return false;
    };
    *payload = NormalizedPayload::file_summary_only(
        FileChangeFacts {
            resource: resource.clone(),
            summary: summary.clone(),
            additions: *additions,
            deletions: *deletions,
            operation: *operation,
        },
        true,
    );
    payload_digest.clear();
    *encoded_payload = None;
    last.exact_payload_bytes = None;
    last.payload_bytes = payload_estimate_bytes(payload).unwrap_or(256);
    true
}

pub(crate) fn validate_batch(
    events: &[AdapterEvent],
    egress: &[AdapterEgress],
    actual_bytes: usize,
) -> Result<(), AdapterPumpError> {
    if events.len() > LIMITS.queues.journal_facts_per_transaction as usize
        || egress.len() > LIMITS.queues.egress_control_frames_inside_total as usize
    {
        return Err(AdapterPumpError::BatchCapacity);
    }
    let mut control_bytes = 0_usize;
    let mut reply_bytes = 0_usize;
    for value in egress {
        let len = value.frame().wire_len();
        if value.token().is_reply() {
            reply_bytes = reply_bytes
                .checked_add(len)
                .ok_or(AdapterPumpError::BatchCapacity)?;
        } else {
            control_bytes = control_bytes
                .checked_add(len)
                .ok_or(AdapterPumpError::BatchCapacity)?;
        }
    }
    let egress_bytes = control_bytes
        .checked_add(reply_bytes)
        .ok_or(AdapterPumpError::BatchCapacity)?;
    let maximum = (LIMITS.queues.journal_bytes_per_transaction as usize)
        .checked_add(LIMITS.queues.egress_control_bytes_inside_total as usize)
        .and_then(|sum| sum.checked_add(BATCH_REPLY_EGRESS_BYTES))
        .ok_or(AdapterPumpError::BatchCapacity)?;
    if control_bytes > LIMITS.queues.egress_control_bytes_inside_total as usize
        || reply_bytes > BATCH_REPLY_EGRESS_BYTES
        || actual_bytes < egress_bytes
        || actual_bytes > maximum
    {
        return Err(AdapterPumpError::BatchCapacity);
    }
    Ok(())
}
