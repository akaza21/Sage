use sage_acp_core::{PayloadWriter, PumpIntent, hex};
use sage_acp_protocol::{
    contract::SageTurnId,
    intent::{ExternalId, NormalizedPayload},
    lifecycle::ItemLifecycle,
    scheduler::RuntimeOwner,
};
use sage_acp_store::{
    AdapterInboundBatchCommand, AdapterInboundEvent, AdapterStoreOwner, ItemIngressCommand,
};
use sage_core::limits::LIMITS;

use crate::adapter_pump::{
    DurableAdapterEvent, JournalRejectReason as Reject, PumpJournalError, TurnScope,
};

mod convert;

pub(super) const fn reject(reason: Reject) -> PumpJournalError {
    PumpJournalError::Rejected(reason)
}

fn ensure(accepted: bool, reason: Reject) -> Result<(), PumpJournalError> {
    if accepted {
        Ok(())
    } else {
        Err(reject(reason))
    }
}

pub(super) fn build_command(
    intent: &PumpIntent,
    events: Vec<DurableAdapterEvent>,
    actual_bytes: usize,
) -> Result<AdapterInboundBatchCommand, PumpJournalError> {
    let limit = LIMITS.queues.journal_bytes_per_transaction as usize;
    ensure(
        (1..=LIMITS.queues.journal_facts_per_transaction as usize).contains(&events.len())
            && (1..=limit).contains(&actual_bytes),
        Reject::BatchShape,
    )?;
    let batch = Batch {
        intent,
        binding_digest: hex(&intent.binding_digest),
    };
    let mut converted = Vec::with_capacity(events.len());
    let mut retained_bytes = intent.owner.id_bytes()
        + intent.active_turn.turn_id.as_str().len()
        + intent.external_session_id.as_str().len()
        + batch.binding_digest.len()
        + events.len() * std::mem::size_of::<AdapterInboundEvent>();
    for event in events {
        let (event, bytes) = batch.convert(event)?;
        retained_bytes = retained_bytes.saturating_add(bytes);
        ensure(retained_bytes <= limit, Reject::Capacity)?;
        converted.push(event);
    }
    AdapterInboundBatchCommand::new(
        AdapterStoreOwner {
            owner: intent.owner.clone(),
            turn_id: intent.active_turn.turn_id.clone(),
            binding_digest: batch.binding_digest,
            external_session_id: intent.external_session_id.clone(),
        },
        actual_bytes,
        retained_bytes,
        converted,
    )
    .map_err(|_| reject(Reject::BatchShape))
}

struct Batch<'a> {
    intent: &'a PumpIntent,
    binding_digest: String,
}

impl Batch<'_> {
    fn scope_bytes(&self, scope: &TurnScope) -> Result<usize, PumpJournalError> {
        self.owned_bytes(&scope.owner, &scope.turn_id, &scope.binding_digest)
    }

    fn owned_bytes(
        &self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
        binding_digest: &str,
    ) -> Result<usize, PumpJournalError> {
        ensure(
            *owner == self.intent.owner
                && *turn_id == self.intent.active_turn.turn_id
                && binding_digest == self.binding_digest,
            Reject::ScopeOrShape,
        )?;
        Ok(owner.id_bytes() + turn_id.as_str().len() + binding_digest.len())
    }

    fn child_bytes(&self, child_thread_id: &ExternalId) -> Result<usize, PumpJournalError> {
        ensure(
            *child_thread_id != self.intent.external_session_id,
            Reject::ScopeOrShape,
        )?;
        Ok(child_thread_id.as_str().len())
    }
}

fn item_bytes(item: &ItemIngressCommand) -> Result<usize, PumpJournalError> {
    let payload_bytes = match &item.encoded_payload {
        Some(encoded) => {
            ensure(
                encoded.digest() == item.payload_digest
                    && encoded.len() <= LIMITS.wire.normalized_item_bytes as usize,
                Reject::PayloadTooLarge,
            )?;
            encoded.len()
        }
        None => verify_payload(&item.payload, &item.payload_digest)?,
    };
    Ok(item.external_item_id.as_str().len() + item.payload_digest.len() + payload_bytes)
}

fn item(
    scope: TurnScope,
    external_item_id: ExternalId,
    lifecycle: ItemLifecycle,
    payload: NormalizedPayload,
    payload_digest: String,
    now_millis: i64,
) -> ItemIngressCommand {
    ItemIngressCommand {
        owner: scope.owner,
        turn_id: scope.turn_id,
        external_item_id,
        activity_id: None,
        payload,
        payload_digest,
        lifecycle,
        tool_state: None,
        now_millis,
        encoded_payload: None,
    }
}

fn verify_payload(
    payload: &NormalizedPayload,
    expected_digest: &str,
) -> Result<usize, PumpJournalError> {
    let mut writer = PayloadWriter::new(LIMITS.wire.normalized_item_bytes as usize, false);
    serde_json::to_writer(&mut writer, payload).map_err(|error| {
        reject(if error.is_io() {
            Reject::PayloadTooLarge
        } else {
            Reject::ScopeOrShape
        })
    })?;
    writer
        .finish()
        .filter(|(_, measured)| measured.digest == expected_digest)
        .map(|(_, measured)| measured.bytes)
        .ok_or(reject(Reject::Corrupt))
}
