use crate::adapter_pump::{DurableAdapterEvent, PumpIntent, PumpJournalError, TurnScope};
use sage_acp_protocol::intent::NormalizedPayload;
use sage_acp_store::store::{
    AdapterInboundBatchCommand, AdapterInboundEvent, AdapterStoreOwner, ItemIngressCommand,
};
use sage_core::limits::LIMITS;

mod agent_write;
mod bytes;
mod child_threads;
mod hashing;
mod permission;

use bytes::owner_bytes;
pub(super) use bytes::scope_heap_bytes;
use hashing::CountingDigest;
#[cfg(test)]
pub(super) use hashing::verify_count;
pub(super) use hashing::{digest, hex};

pub(super) fn build_command(
    intent: &PumpIntent,
    events: Vec<DurableAdapterEvent>,
    actual_bytes: usize,
) -> Result<AdapterInboundBatchCommand, PumpJournalError> {
    let retained_bytes = preflight(intent, &events, actual_bytes)?;
    let mut converted = Vec::new();
    converted
        .try_reserve_exact(events.len())
        .map_err(|_| PumpJournalError::Rejected)?;
    for event in events {
        converted.push(convert(event)?);
    }
    AdapterInboundBatchCommand::new(
        AdapterStoreOwner {
            project_id: intent.project_id.clone(),
            chat_id: intent.chat_id.clone(),
            session_id: intent.session_id.clone(),
            runtime_epoch: intent.runtime_epoch,
            turn_id: intent.active_turn.turn_id.clone(),
            binding_digest: hex(&intent.binding_digest),
            external_session_id: intent.external_session_id.clone(),
        },
        actual_bytes,
        retained_bytes,
        converted,
    )
    .map_err(|_| PumpJournalError::Rejected)
}

fn preflight(
    intent: &PumpIntent,
    events: &[DurableAdapterEvent],
    actual_bytes: usize,
) -> Result<usize, PumpJournalError> {
    if events.is_empty()
        || events.len() > LIMITS.queues.journal_facts_per_transaction as usize
        || actual_bytes == 0
        || actual_bytes > LIMITS.queues.journal_bytes_per_transaction as usize
    {
        return Err(PumpJournalError::Rejected);
    }
    let mut retained = owner_bytes(intent)
        .checked_add(
            events
                .len()
                .saturating_mul(std::mem::size_of::<AdapterInboundEvent>()),
        )
        .ok_or(PumpJournalError::Rejected)?;
    for event in events {
        retained = retained
            .checked_add(event_bytes(intent, event)?)
            .filter(|bytes| *bytes <= LIMITS.queues.journal_bytes_per_transaction as usize)
            .ok_or(PumpJournalError::Rejected)?;
    }
    Ok(retained)
}

fn event_bytes(
    intent: &PumpIntent,
    event: &DurableAdapterEvent,
) -> Result<usize, PumpJournalError> {
    match event {
        DurableAdapterEvent::Turn {
            scope,
            native_turn_id,
            ..
        } => {
            verify_scope(intent, scope)?;
            Ok(native_turn_id.as_ref().map_or(0, |id| id.as_str().len()))
        }
        DurableAdapterEvent::Item {
            scope,
            external_item_id,
            payload_digest,
            encoded_payload: Some(encoded),
            ..
        } => {
            verify_scope(intent, scope)?;
            if encoded.digest() != payload_digest
                || encoded.len() > LIMITS.wire.normalized_item_bytes as usize
            {
                return Err(PumpJournalError::Rejected);
            }
            Ok(scope_heap_bytes(scope)
                + external_item_id.as_str().len()
                + payload_digest.len()
                + encoded.len())
        }
        DurableAdapterEvent::Item {
            scope,
            external_item_id,
            payload,
            payload_digest,
            encoded_payload: None,
            ..
        }
        | DurableAdapterEvent::RuntimePayload {
            scope,
            external_item_id,
            payload,
            payload_digest,
            ..
        } => {
            verify_scope(intent, scope)?;
            if matches!(
                event,
                DurableAdapterEvent::RuntimePayload { payload, .. }
                    if !matches!(
                        payload,
                        NormalizedPayload::Error { .. }
                            | NormalizedPayload::Unsupported { .. }
                    )
            ) {
                return Err(PumpJournalError::Rejected);
            }
            let payload_bytes = verify_payload(payload, payload_digest)?;
            Ok(scope_heap_bytes(scope)
                + external_item_id.as_str().len()
                + payload_digest.len()
                + payload_bytes)
        }
        event @ DurableAdapterEvent::ChildThreadItem { .. } => {
            child_threads::event_bytes(intent, event)
        }
        event @ DurableAdapterEvent::ChildLiveItem { .. } => {
            child_threads::live_event_bytes(intent, event)
        }
        DurableAdapterEvent::ChildTurnStatus {
            scope,
            child_thread_id,
            child_turn_id,
            status,
            ..
        } => {
            verify_scope(intent, scope)?;
            if child_thread_id == &intent.external_session_id || !status.is_terminal() {
                return Err(PumpJournalError::Rejected);
            }
            Ok(scope_heap_bytes(scope)
                + child_thread_id.as_str().len()
                + child_turn_id.as_str().len()
                + 32)
        }
        DurableAdapterEvent::UsageSnapshot {
            scope,
            input_tokens,
            output_tokens,
            context_window,
            ..
        } => {
            verify_scope(intent, scope)?;
            let payload = NormalizedPayload::Usage {
                input_tokens: *input_tokens,
                output_tokens: *output_tokens,
                context_window: *context_window,
            };
            let payload_bytes = serde_json::to_vec(&payload)
                .map_err(|_| PumpJournalError::Rejected)?
                .len();
            if payload_bytes > LIMITS.wire.normalized_item_bytes as usize {
                return Err(PumpJournalError::Rejected);
            }
            Ok(scope_heap_bytes(scope) + payload_bytes)
        }
        DurableAdapterEvent::TurnSpend {
            scope,
            model_id,
            provider_id,
            ..
        } => {
            verify_scope(intent, scope)?;
            Ok(scope_heap_bytes(scope)
                + model_id.as_ref().map_or(0, String::len)
                + provider_id.as_ref().map_or(0, String::len)
                + 64)
        }
        DurableAdapterEvent::ActivityItem(activity) => {
            super::activity::event_bytes(intent, activity)
        }
        DurableAdapterEvent::Session { scope, event, .. } => {
            super::session_event::event_bytes(intent, scope, event)
        }
        DurableAdapterEvent::TerminalReason {
            scope,
            message,
            remediation,
            ..
        } => super::terminal_reason::event_bytes(
            intent,
            scope,
            message.as_ref(),
            remediation.as_ref(),
        ),
        DurableAdapterEvent::FilePair {
            scope,
            external_item_id,
            old_text,
            new_text,
            ..
        } => {
            verify_scope(intent, scope)?;
            if old_text.len() > sage_core::limits::DIFF_SIDE_BYTES_MAX
                || new_text.len() > sage_core::limits::DIFF_SIDE_BYTES_MAX
            {
                return Err(PumpJournalError::Rejected);
            }
            Ok(scope_heap_bytes(scope)
                + external_item_id.as_str().len()
                + old_text.len()
                + new_text.len())
        }
        event @ DurableAdapterEvent::AgentWrite { .. } => agent_write::event_bytes(intent, event),
        event @ (DurableAdapterEvent::PermissionRequest { .. }
        | DurableAdapterEvent::PermissionResolved { .. }) => permission::event_bytes(intent, event),
    }
}

fn convert(event: DurableAdapterEvent) -> Result<AdapterInboundEvent, PumpJournalError> {
    Ok(match event {
        DurableAdapterEvent::Turn {
            state,
            native_turn_id,
            now_millis,
            ..
        } => AdapterInboundEvent::Turn {
            native_turn_id,
            state,
            now_millis,
        },
        DurableAdapterEvent::Item {
            scope,
            external_item_id,
            lifecycle,
            tool_state,
            payload,
            payload_digest,
            encoded_payload,
            now_millis,
        } => AdapterInboundEvent::Item(ItemIngressCommand {
            encoded_payload,
            project_id: scope.project_id,
            chat_id: scope.chat_id,
            session_id: scope.session_id,
            turn_id: scope.turn_id,
            runtime_epoch: scope.runtime_epoch,
            external_item_id,
            activity_id: None,
            payload,
            payload_digest,
            lifecycle,
            tool_state,
            now_millis,
        }),
        event @ DurableAdapterEvent::ChildThreadItem { .. } => child_threads::convert(event),
        event @ DurableAdapterEvent::ChildLiveItem { .. } => child_threads::convert_live(event),
        DurableAdapterEvent::ChildTurnStatus {
            child_thread_id,
            child_turn_id,
            status,
            now_millis,
            ..
        } => AdapterInboundEvent::ChildTurnStatus {
            child_thread_id,
            child_turn_id,
            status,
            now_millis,
        },
        DurableAdapterEvent::ActivityItem(activity) => super::activity::convert(*activity)?,
        DurableAdapterEvent::Session {
            event, now_millis, ..
        } => super::session_event::convert(event, now_millis),
        DurableAdapterEvent::UsageSnapshot {
            scope: _,
            input_tokens,
            output_tokens,
            context_window,
            now_millis,
        } => AdapterInboundEvent::UsageSnapshot(sage_acp_store::store::TurnUsageSnapshotCommand {
            input_tokens,
            output_tokens,
            context_window,
            now_millis,
        }),
        DurableAdapterEvent::TurnSpend {
            scope: _,
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
            cost_micros,
            model_id,
            provider_id,
            now_millis,
        } => AdapterInboundEvent::TurnSpend(sage_acp_store::store::TurnSpendCommand {
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
            cost_micros,
            model_id,
            provider_id,
            now_millis,
        }),
        DurableAdapterEvent::TerminalReason {
            reason,
            message,
            remediation,
            resets_at_ms,
            now_millis,
            ..
        } => {
            super::terminal_reason::convert(reason, message, remediation, resets_at_ms, now_millis)
        }
        DurableAdapterEvent::FilePair {
            scope,
            external_item_id,
            old_text,
            new_text,
            now_millis,
        } => AdapterInboundEvent::FilePair(sage_acp_store::store::FilePairCommand {
            project_id: scope.project_id,
            chat_id: scope.chat_id,
            session_id: scope.session_id,
            turn_id: scope.turn_id,
            runtime_epoch: scope.runtime_epoch,
            external_item_id,
            old_text,
            new_text,
            now_millis,
        }),
        event @ DurableAdapterEvent::AgentWrite { .. } => agent_write::convert(event)?,
        event @ (DurableAdapterEvent::PermissionRequest { .. }
        | DurableAdapterEvent::PermissionResolved { .. }) => permission::convert(event)?,
        DurableAdapterEvent::RuntimePayload {
            scope,
            external_item_id,
            payload,
            payload_digest,
            now_millis,
        } => AdapterInboundEvent::Item(ItemIngressCommand {
            encoded_payload: None,
            project_id: scope.project_id,
            chat_id: scope.chat_id,
            session_id: scope.session_id,
            turn_id: scope.turn_id,
            runtime_epoch: scope.runtime_epoch,
            external_item_id,
            activity_id: None,
            lifecycle: runtime_lifecycle(&payload).ok_or(PumpJournalError::Rejected)?,
            tool_state: None,
            payload,
            payload_digest,
            now_millis,
        }),
    })
}

pub(super) fn verify_scope(intent: &PumpIntent, scope: &TurnScope) -> Result<(), PumpJournalError> {
    if scope.project_id == intent.project_id
        && scope.chat_id == intent.chat_id
        && scope.session_id == intent.session_id
        && scope.runtime_epoch == intent.runtime_epoch
        && scope.turn_id == intent.active_turn.turn_id
        && scope.binding_digest == hex(&intent.binding_digest)
    {
        Ok(())
    } else {
        Err(PumpJournalError::Rejected)
    }
}

pub(super) fn verify_payload(
    payload: &NormalizedPayload,
    expected_digest: &str,
) -> Result<usize, PumpJournalError> {
    #[cfg(test)]
    hashing::record_verify();
    let mut sink = CountingDigest::default();
    serde_json::to_writer(&mut sink, payload).map_err(|_| PumpJournalError::Rejected)?;
    sink.matched(expected_digest)
        .ok_or(PumpJournalError::Rejected)
}

fn runtime_lifecycle(
    payload: &NormalizedPayload,
) -> Option<sage_acp_protocol::lifecycle::ItemLifecycle> {
    use sage_acp_protocol::lifecycle::ItemLifecycle;
    match payload {
        NormalizedPayload::Error { .. } => Some(ItemLifecycle::Failed),
        NormalizedPayload::Unsupported { .. } => Some(ItemLifecycle::Unsupported),
        _ => None,
    }
}
