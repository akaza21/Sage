use std::collections::HashSet;

use rusqlite::Transaction;
use sage_acp_protocol::{
    codex_protocol::{
        ChildTranscriptSnapshot, MAX_ITEMS, MAX_SNAPSHOT_BYTES, MAX_TURNS, encoded_snapshot_bytes,
    },
    intent::ExternalId,
};

use super::{ChildTranscriptScope, ChildTranscriptStoreError};
use crate::store::{AdapterStoreOwner, StoreError, facts::owner_params, rows::Rows};

pub(super) const SNAPSHOT_BUDGET: usize = MAX_SNAPSHOT_BYTES - 64;

/// Verifies the child's active binding in a single query and returns its scope
/// plus the turn recorded in `acp_child_thread_states`, if any.
pub(super) fn open_child_binding(
    transaction: &Transaction<'_>,
    owner: &AdapterStoreOwner,
    child: &ExternalId,
) -> Result<(ChildTranscriptScope, Option<String>), StoreError> {
    let (item_id, recorded_turn): (String, Option<String>) = transaction
        .cached_maybe(
            "SELECT b.item_id, s.turn_id
             FROM acp_child_thread_bindings b
             JOIN acp_child_thread_owners o ON o.native_child_thread_id=b.native_child_thread_id
             JOIN items i ON i.id=b.item_id
             JOIN agent_sessions ag ON ag.id=b.session_id
             JOIN chat_session_heads h ON h.project_id=b.project_id AND h.chat_id=b.chat_id
             JOIN session_runtime_epochs e ON e.project_id=b.project_id AND e.chat_id=b.chat_id
               AND e.session_id=b.session_id AND e.runtime_epoch=b.runtime_epoch
             LEFT JOIN acp_child_thread_states s ON s.native_child_thread_id=b.native_child_thread_id
             WHERE b.native_child_thread_id=?1 AND b.project_id=?2 AND b.chat_id=?3
               AND b.session_id=?4 AND b.runtime_epoch=?5
               AND o.project_id=b.project_id AND o.chat_id=b.chat_id
               AND o.session_id=b.session_id AND o.runtime_epoch=b.runtime_epoch
               AND o.parent_thread_id=?6 AND length(o.source) > 0
               AND i.project_id=b.project_id AND i.chat_id=b.chat_id
               AND i.session_id=b.session_id AND i.turn_id=b.turn_id
               AND i.runtime_epoch=b.runtime_epoch AND i.kind='collaboration'
               AND ag.project_id=b.project_id AND ag.chat_id=b.chat_id
               AND ag.external_session_id=?6 AND ag.state IN ('ready','active')
               AND h.session_id=b.session_id AND e.state='running'
               AND NOT EXISTS(SELECT 1 FROM session_runtime_epochs later
                 WHERE later.session_id=b.session_id AND later.runtime_epoch>b.runtime_epoch)",
            owner_params![[child.as_str()], owner.owner, owner.external_session_id.as_str()],
        )?
        .ok_or(StoreError::Conflict("childTranscriptOwner"))?;
    let scope = ChildTranscriptScope {
        owner: owner.owner.clone(),
        item_id,
        child_thread_id: child.as_str().to_owned(),
        parent_thread_id: owner.external_session_id.as_str().to_owned(),
    };
    Ok((scope, recorded_turn))
}

/// A transcript within its bounds that names each turn once, so it has one order.
pub(super) fn validate_bounds(
    snapshot: &ChildTranscriptSnapshot,
) -> Result<(), ChildTranscriptStoreError> {
    let mut ids = HashSet::with_capacity(snapshot.turns.len());
    if !snapshot
        .turns
        .iter()
        .all(|turn| ids.insert(turn.id.as_str()))
    {
        return Err(ChildTranscriptStoreError::Corrupt);
    }
    let items: usize = snapshot.turns.iter().map(|turn| turn.items.len()).sum();
    let bytes = encoded_snapshot_bytes(snapshot).map_err(|_| ChildTranscriptStoreError::Corrupt)?;
    if snapshot.turns.len() > MAX_TURNS || items > MAX_ITEMS || bytes > SNAPSHOT_BUDGET {
        return Err(ChildTranscriptStoreError::Capacity);
    }
    Ok(())
}

pub(super) fn store_error(error: ChildTranscriptStoreError) -> StoreError {
    match error {
        ChildTranscriptStoreError::Stale => StoreError::Conflict("childTranscriptOwner"),
        ChildTranscriptStoreError::Storage(error) => StoreError::Database(error),
        ChildTranscriptStoreError::Corrupt => StoreError::Corrupt("childTranscript"),
        ChildTranscriptStoreError::Capacity => StoreError::Capacity {
            resource: "childTranscript",
            limit: MAX_SNAPSHOT_BYTES as u64,
        },
        ChildTranscriptStoreError::Projection(error) => error,
    }
}
