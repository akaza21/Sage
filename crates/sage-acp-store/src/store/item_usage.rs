use rusqlite::{Transaction, params};

use sage_core::limits::LIMITS;

use sage_acp_protocol::contract::{ProjectionRevision, SageItemId};

use super::{
    ItemIngressCommand, StoreError,
    facts::append_fact_payload,
    state::item_lifecycle_text,
    store_error::check_add,
    usage::{self, Growth},
};

pub(super) fn ensure_capacity(
    transaction: &Transaction<'_>,
    command: &ItemIngressCommand,
    count: i64,
    bytes: i64,
) -> Result<i64, StoreError> {
    let turn: (i64, i64, i64) = transaction.query_row(
        "SELECT COUNT(*),COALESCE(SUM(payload_bytes),0)
         + COALESCE((SELECT SUM(old_bytes+new_bytes) FROM acp_file_change_snapshots
            WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND turn_id=?4
              AND runtime_epoch=?5),0),COALESCE(MAX(ordinal),-1)+1
         FROM items WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND turn_id=?4
           AND runtime_epoch=?5",
        params![
            command.project_id.as_str(),
            command.chat_id.as_str(),
            command.session_id.as_str(),
            command.turn_id.as_str(),
            command.runtime_epoch.get() as i64
        ],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    check_add(turn.0, count, LIMITS.wire.items_per_turn, "turnItems")?;
    check_add(
        turn.1,
        bytes,
        LIMITS.wire.item_bytes_per_turn,
        "turnItemBytes",
    )?;
    usage::ensure_capacity(
        transaction,
        command.session_id.as_str(),
        Growth::items(count, bytes),
    )?;
    if turn.2 < 0 {
        return Err(StoreError::CounterExhausted);
    }
    Ok(turn.2)
}

pub(super) fn append_fact(
    transaction: &Transaction<'_>,
    command: &ItemIngressCommand,
    item: &SageItemId,
    projection: ProjectionRevision,
) -> Result<(), StoreError> {
    let payload = serde_json::to_string(&serde_json::json!({
        "kind": "itemIngress",
        "entityId": item.as_str(),
        "state": item_lifecycle_text(command.lifecycle)
    }))
    .map_err(|_| StoreError::Corrupt("item fact"))?;
    append_fact_payload(
        transaction,
        command.project_id.as_str(),
        command.chat_id.as_str(),
        command.session_id.as_str(),
        Some(command.turn_id.as_str()),
        "itemIngress",
        &payload,
        projection,
        command.now_millis,
    )
}
