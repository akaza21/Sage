use crate::store::store_error::require;
use rusqlite::Transaction;

use super::{AdapterInboundEvent, AdapterStoreOwner, StoreError};
use crate::store::{EncodedItemPayload, facts::SessionWrite, snapshots::rows::OTHER_FILE};
use sage_acp_protocol::intent::NormalizedPayload;

const TURN_RETENTION_LIMITED_KIND: &str = "turnRetentionLimited";

#[derive(Default)]
struct RetentionDropSummary {
    dropped_items: u64,
    dropped_bytes: u64,
    resource: &'static str,
    limit: u64,
    now_millis: i64,
}

impl RetentionDropSummary {
    fn record(&mut self, resource: &'static str, limit: u64, bytes: u64, now_millis: i64) {
        self.dropped_items = self.dropped_items.saturating_add(1);
        self.dropped_bytes = self.dropped_bytes.saturating_add(bytes);
        self.resource = resource;
        self.limit = limit;
        self.now_millis = self.now_millis.max(now_millis);
    }
}

/// A pair's pending metadata is never published on its own. Both events must
/// be adjacent and owner/key matched in the same already-bounded batch.
///
/// Observation-plane events execute inside a per-event `SAVEPOINT obs_event` so
/// per-turn capacity overflow (`turnItems` / `turnItemBytes`) degrades only
/// that observation event and records one `turnRetentionLimited` session fact,
/// allowing sibling events and terminal `Turn` transitions in the same batch to
/// commit cleanly.
pub(super) fn apply_events(
    transaction: &Transaction<'_>,
    owner: &AdapterStoreOwner,
    events: &[AdapterInboundEvent],
    capture: &mut super::stream_delta::StreamDeltaCapture,
) -> Result<bool, StoreError> {
    let coalesced = super::child_coalesce::coalesce_child_live_events(events);
    let mut events = coalesced.iter();
    let mut applied = false;
    let mut retention = RetentionDropSummary::default();
    while let Some(event) = events.next() {
        if let AdapterInboundEvent::Item(item) = event
            && matches!(
                item.payload,
                NormalizedPayload::FileChangeDiff {
                    pair_available: true,
                    ..
                }
            )
        {
            let Some(AdapterInboundEvent::FilePair(pair)) = events.next() else {
                return Err(StoreError::BatchShape);
            };
            super::scope::verify_item_scope(owner, item)?;
            super::scope::verify_scope(owner, pair, pair.owner.runtime_epoch, "adapterItemOwner")?;
            require(
                item.external_item_id == pair.external_item_id,
                "filePairItem",
            )?;
            capture.mark_non_delta();
            let approx_bytes = item_encoded_bytes(item)
                .saturating_add(pair.old_text.len() as u64)
                .saturating_add(pair.new_text.len() as u64);
            applied |= run_observation_savepoint(
                transaction,
                &mut retention,
                approx_bytes,
                item.now_millis,
                || super::super::snapshots::apply_pair_in(transaction, item, pair),
            )?;
        } else if is_degradable_observation_event(event) {
            let (approx_bytes, now_millis) = observation_event_metrics(event);
            applied |= run_observation_savepoint(
                transaction,
                &mut retention,
                approx_bytes,
                now_millis,
                || super::apply_event(transaction, owner, event, capture),
            )?;
        } else {
            applied |= super::apply_event(transaction, owner, event, capture)?;
        }
    }
    if retention.dropped_items > 0 {
        capture.mark_non_delta();
        applied |= record_retention_limited(transaction, owner, &retention)?;
    }
    Ok(applied)
}

fn is_degradable_observation_event(event: &AdapterInboundEvent) -> bool {
    match event {
        AdapterInboundEvent::Item(item) => {
            !matches!(item.payload, NormalizedPayload::PermissionRequest { .. })
        }
        AdapterInboundEvent::ChildThreadItem { .. }
        | AdapterInboundEvent::ChildLiveItem(_)
        | AdapterInboundEvent::ActivityItem(_) => true,
        _ => false,
    }
}

fn item_encoded_bytes(item: &crate::store::ItemIngressCommand) -> u64 {
    item.encoded_payload
        .as_ref()
        .map_or(0, EncodedItemPayload::len) as u64
}

fn observation_event_metrics(event: &AdapterInboundEvent) -> (u64, i64) {
    match event {
        AdapterInboundEvent::Item(item) | AdapterInboundEvent::ChildThreadItem { item, .. } => {
            (item_encoded_bytes(item), item.now_millis)
        }
        AdapterInboundEvent::ChildLiveItem(item) => (0, item.now_millis),
        AdapterInboundEvent::ActivityItem(activity) => {
            (item_encoded_bytes(&activity.item), activity.item.now_millis)
        }
        _ => (0, 0),
    }
}

fn is_turn_retention_capacity(error: &StoreError) -> Option<(&'static str, u64)> {
    match error {
        StoreError::Capacity { resource, limit }
            if matches!(*resource, "turnItems" | "turnItemBytes") =>
        {
            Some((*resource, *limit))
        }
        _ => None,
    }
}

fn run_observation_savepoint<F>(
    transaction: &Transaction<'_>,
    retention: &mut RetentionDropSummary,
    approx_bytes: u64,
    now_millis: i64,
    operation: F,
) -> Result<bool, StoreError>
where
    F: FnOnce() -> Result<bool, StoreError>,
{
    transaction.execute_batch("SAVEPOINT obs_event")?;
    match operation() {
        Ok(applied) => {
            transaction.execute_batch("RELEASE SAVEPOINT obs_event")?;
            Ok(applied)
        }
        Err(error) => {
            let rolled_back = transaction
                .execute_batch("ROLLBACK TO SAVEPOINT obs_event; RELEASE SAVEPOINT obs_event");
            if let Some((resource, limit)) = is_turn_retention_capacity(&error) {
                rolled_back?;
                retention.record(resource, limit, approx_bytes, now_millis);
                Ok(false)
            } else if matches!(error, StoreError::Conflict(resource) if resource == OTHER_FILE) {
                rolled_back?;
                tracing::warn!("kept the saved file change, its update names another file");
                Ok(false)
            } else {
                Err(error)
            }
        }
    }
}

fn record_retention_limited(
    transaction: &Transaction<'_>,
    owner: &AdapterStoreOwner,
    retention: &RetentionDropSummary,
) -> Result<bool, StoreError> {
    tracing::warn!(
        project_id = owner.owner.project_id.as_str(),
        chat_id = owner.owner.chat_id.as_str(),
        session_id = owner.owner.session_id.as_str(),
        turn_id = owner.turn_id.as_str(),
        resource = retention.resource,
        limit = retention.limit,
        dropped_items = retention.dropped_items,
        dropped_bytes = retention.dropped_bytes,
        "turn observation retention limit reached; degraded observation events in batch"
    );
    let payload = serde_json::json!({
        "kind": TURN_RETENTION_LIMITED_KIND,
        "turnId": owner.turn_id.as_str(),
        "resource": retention.resource,
        "limit": retention.limit,
        "droppedItems": retention.dropped_items,
        "droppedBytes": retention.dropped_bytes,
    })
    .to_string();
    transaction.execute_batch("SAVEPOINT retention_fact")?;
    let attempt = (|| -> Result<bool, StoreError> {
        let write = SessionWrite::begin(transaction, owner, retention.now_millis)?;
        write.fact(TURN_RETENTION_LIMITED_KIND, &payload)?;
        write.publish()?;
        Ok(true)
    })();
    match attempt {
        Ok(applied) => {
            transaction.execute_batch("RELEASE SAVEPOINT retention_fact")?;
            Ok(applied)
        }
        Err(StoreError::Capacity { resource, limit }) => {
            transaction.execute_batch(
                "ROLLBACK TO SAVEPOINT retention_fact; RELEASE SAVEPOINT retention_fact",
            )?;
            tracing::warn!(
                session_id = owner.owner.session_id.as_str(),
                turn_id = owner.turn_id.as_str(),
                resource,
                limit,
                "could not append turnRetentionLimited fact because fact capacity is full"
            );
            Ok(false)
        }
        Err(error) => {
            let _ = transaction.execute_batch(
                "ROLLBACK TO SAVEPOINT retention_fact; RELEASE SAVEPOINT retention_fact",
            );
            Err(error)
        }
    }
}
