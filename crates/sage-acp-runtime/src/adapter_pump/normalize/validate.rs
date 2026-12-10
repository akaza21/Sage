use sage_acp_core::{AdapterEgress, AdapterEvent, BATCH_REPLY_EGRESS_BYTES};
use sage_core::limits::LIMITS;

use super::super::error::AdapterPumpError;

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
