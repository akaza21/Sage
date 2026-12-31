use rusqlite::{Transaction, params};
use sage_acp_protocol::{
    codex_protocol::{
        ChildTranscriptSnapshot, MAX_SNAPSHOT_BYTES, encoded_envelope_bytes, encoded_item_bytes,
        encoded_snapshot_bytes,
    },
    lifecycle::ToolState,
};

use super::incremental::{ChildMeta, role_to_str, stub_json};
use super::{
    ChildTranscriptScope, ChildTranscriptStoreError, child_projection_epoch, decode_snapshot,
    make_room,
};
use crate::store::{facts::owner_params, rows::Rows};

pub(super) fn ensure_normalized(
    transaction: &Transaction<'_>,
    scope: &ChildTranscriptScope,
) -> Result<Option<ChildMeta>, ChildTranscriptStoreError> {
    type Row = (
        Option<String>,
        Option<bool>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
    );
    let existing: Option<Row> = transaction.cached_maybe(
        "SELECT CASE WHEN m.native_child_thread_id IS NULL THEN t.snapshot_json ELSE NULL END,
                m.retention_limited, m.turn_count, m.item_count, m.next_sequence, m.logical_bytes
         FROM acp_child_thread_transcripts t
         LEFT JOIN acp_child_thread_meta m
           ON m.native_child_thread_id = t.native_child_thread_id
         WHERE t.native_child_thread_id=?1 AND t.project_id=?2 AND t.chat_id=?3
           AND t.session_id=?4 AND t.runtime_epoch=?5 AND t.parent_thread_id=?6",
        owner_params![[scope.child_thread_id], scope.owner, scope.parent_thread_id],
    )?;
    let Some((legacy_json, retention_limited, turn_count, item_count, next_seq, logical_bytes)) =
        existing
    else {
        return Ok(None);
    };
    if let (Some(rl), Some(tc), Some(ic), Some(ns), Some(lb)) = (
        retention_limited,
        turn_count,
        item_count,
        next_seq,
        logical_bytes,
    ) {
        return Ok(Some(ChildMeta {
            retention_limited: rl,
            turn_count: usize::try_from(tc).map_err(|_| ChildTranscriptStoreError::Corrupt)?,
            item_count: usize::try_from(ic).map_err(|_| ChildTranscriptStoreError::Corrupt)?,
            next_sequence: u64::try_from(ns).map_err(|_| ChildTranscriptStoreError::Corrupt)?,
            logical_bytes: usize::try_from(lb).map_err(|_| ChildTranscriptStoreError::Corrupt)?,
        }));
    }
    let snapshot = decode_snapshot(legacy_json.ok_or(ChildTranscriptStoreError::Corrupt)?)?;
    let meta = write_normalized_rows(transaction, &scope.child_thread_id, &snapshot)?;
    let stub = stub_json(
        &scope.child_thread_id,
        &scope.parent_thread_id,
        snapshot.retention_limited,
    )?;
    transaction.execute(
        "UPDATE acp_child_thread_transcripts
         SET snapshot_json=?2, snapshot_bytes=?3
         WHERE native_child_thread_id=?1",
        params![scope.child_thread_id, stub, stub.len() as i64],
    )?;
    Ok(Some(meta))
}

pub(super) fn write_full_normalized(
    transaction: &Transaction<'_>,
    scope: &ChildTranscriptScope,
    snapshot: &ChildTranscriptSnapshot,
    now_millis: i64,
    advance_epoch: bool,
) -> Result<(), ChildTranscriptStoreError> {
    let logical_bytes =
        encoded_snapshot_bytes(snapshot).map_err(|_| ChildTranscriptStoreError::Corrupt)?;
    if logical_bytes > MAX_SNAPSHOT_BYTES - 64 {
        return Err(ChildTranscriptStoreError::Capacity);
    }
    upsert_stub_header(
        transaction,
        scope,
        snapshot.retention_limited,
        now_millis,
        advance_epoch,
    )?;
    let _ = write_normalized_rows(transaction, &scope.child_thread_id, snapshot)?;
    Ok(())
}

fn write_normalized_rows(
    transaction: &Transaction<'_>,
    child_thread_id: &str,
    snapshot: &ChildTranscriptSnapshot,
) -> Result<ChildMeta, ChildTranscriptStoreError> {
    let logical_bytes =
        encoded_snapshot_bytes(snapshot).map_err(|_| ChildTranscriptStoreError::Corrupt)?;
    transaction.execute(
        "DELETE FROM acp_child_thread_turns WHERE native_child_thread_id=?1",
        [child_thread_id],
    )?;
    transaction.execute(
        "DELETE FROM acp_child_thread_meta WHERE native_child_thread_id=?1",
        [child_thread_id],
    )?;
    let mut total_items = 0_usize;
    let mut max_seq = 0_u64;
    let mut turn_stmt = transaction.prepare_cached(
        "INSERT INTO acp_child_thread_turns
         (native_child_thread_id, turn_ordinal, turn_id, status, item_count)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    let mut item_stmt = transaction.prepare_cached(
        "INSERT INTO acp_child_thread_items
         (native_child_thread_id, turn_id, item_id, item_ordinal, role,
          observed_sequence, lifecycle, tool_state, payload_json, encoded_bytes)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
    )?;
    for (turn_ord, turn) in snapshot.turns.iter().enumerate() {
        turn_stmt.execute(params![
            child_thread_id,
            turn_ord as i64,
            turn.id,
            turn.status,
            turn.items.len() as i64,
        ])?;
        for (item_ord, item) in turn.items.iter().enumerate() {
            total_items += 1;
            if let Some(seq) = item.observed_sequence {
                max_seq = max_seq.max(seq);
            }
            let payload_json = serde_json::to_string(&item.payload)
                .map_err(|_| ChildTranscriptStoreError::Corrupt)?;
            let item_bytes =
                encoded_item_bytes(item).map_err(|_| ChildTranscriptStoreError::Corrupt)?;
            item_stmt.execute(params![
                child_thread_id,
                turn.id,
                item.id,
                item_ord as i64,
                role_to_str(item.role),
                item.observed_sequence.map(|v| v as i64),
                item.lifecycle.as_str(),
                item.tool_state.map(ToolState::as_str),
                payload_json,
                item_bytes as i64,
            ])?;
        }
    }
    let meta = ChildMeta {
        retention_limited: snapshot.retention_limited,
        turn_count: snapshot.turns.len(),
        item_count: total_items,
        next_sequence: max_seq.saturating_add(1),
        logical_bytes,
    };
    upsert_meta(transaction, child_thread_id, meta)?;
    Ok(meta)
}

pub(super) fn upsert_meta(
    transaction: &Transaction<'_>,
    child_thread_id: &str,
    meta: ChildMeta,
) -> Result<(), rusqlite::Error> {
    transaction.execute(
        "INSERT INTO acp_child_thread_meta
         (native_child_thread_id, retention_limited, turn_count, item_count, next_sequence, logical_bytes)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(native_child_thread_id) DO UPDATE SET
           retention_limited=excluded.retention_limited,
           turn_count=excluded.turn_count,
           item_count=excluded.item_count,
           next_sequence=excluded.next_sequence,
           logical_bytes=excluded.logical_bytes",
        params![
            child_thread_id,
            meta.retention_limited,
            meta.turn_count as i64,
            meta.item_count as i64,
            meta.next_sequence as i64,
            meta.logical_bytes as i64,
        ],
    )?;
    Ok(())
}

pub(super) fn upsert_stub_header(
    transaction: &Transaction<'_>,
    scope: &ChildTranscriptScope,
    retention_limited: bool,
    now_millis: i64,
    advance_epoch: bool,
) -> Result<(), ChildTranscriptStoreError> {
    let current = child_projection_epoch(
        transaction,
        scope.owner.project_id.as_str(),
        scope.owner.chat_id.as_str(),
    )? as i64;
    let stamp = if advance_epoch {
        now_millis.max(current.saturating_add(1))
    } else {
        current
    };
    let stub = stub_json(
        &scope.child_thread_id,
        &scope.parent_thread_id,
        retention_limited,
    )?;
    make_room(transaction, scope)?;
    transaction.execute(
        "INSERT INTO acp_child_thread_transcripts
         (native_child_thread_id,project_id,chat_id,session_id,runtime_epoch,parent_thread_id,
          snapshot_json,snapshot_bytes,updated_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
         ON CONFLICT(native_child_thread_id) DO UPDATE SET
           snapshot_json=excluded.snapshot_json,snapshot_bytes=excluded.snapshot_bytes,
           updated_at=CASE WHEN ?10 THEN excluded.updated_at ELSE updated_at END",
        owner_params![
            [scope.child_thread_id],
            scope.owner,
            scope.parent_thread_id,
            stub,
            stub.len() as i64,
            stamp,
            advance_epoch
        ],
    )?;
    Ok(())
}

pub(super) fn bump_updated_at(
    transaction: &Transaction<'_>,
    scope: &ChildTranscriptScope,
    now_millis: i64,
) -> Result<(), ChildTranscriptStoreError> {
    let current = child_projection_epoch(
        transaction,
        scope.owner.project_id.as_str(),
        scope.owner.chat_id.as_str(),
    )? as i64;
    let stamp = now_millis.max(current.saturating_add(1));
    transaction
        .prepare_cached(
            "UPDATE acp_child_thread_transcripts SET updated_at=?2 WHERE native_child_thread_id=?1",
        )?
        .execute(params![scope.child_thread_id, stamp])?;
    Ok(())
}

pub(super) fn mark_retention_limited(
    transaction: &Transaction<'_>,
    scope: &ChildTranscriptScope,
    existing: Option<ChildMeta>,
    now_millis: i64,
) -> Result<bool, ChildTranscriptStoreError> {
    match existing {
        Some(meta) if meta.retention_limited => Ok(false),
        Some(mut meta) => {
            let old_env =
                encoded_envelope_bytes(&scope.child_thread_id, &scope.parent_thread_id, false)
                    .map_err(|_| ChildTranscriptStoreError::Corrupt)?;
            let new_env =
                encoded_envelope_bytes(&scope.child_thread_id, &scope.parent_thread_id, true)
                    .map_err(|_| ChildTranscriptStoreError::Corrupt)?;
            let adjusted = (meta.logical_bytes as isize) + (new_env as isize) - (old_env as isize);
            meta.retention_limited = true;
            meta.logical_bytes =
                usize::try_from(adjusted).map_err(|_| ChildTranscriptStoreError::Corrupt)?;
            upsert_stub_header(transaction, scope, true, now_millis, true)?;
            upsert_meta(transaction, &scope.child_thread_id, meta)?;
            Ok(true)
        }
        None => {
            let env_bytes =
                encoded_envelope_bytes(&scope.child_thread_id, &scope.parent_thread_id, true)
                    .map_err(|_| ChildTranscriptStoreError::Corrupt)?;
            let meta = ChildMeta {
                retention_limited: true,
                turn_count: 0,
                item_count: 0,
                next_sequence: 1,
                logical_bytes: env_bytes,
            };
            upsert_stub_header(transaction, scope, true, now_millis, true)?;
            upsert_meta(transaction, &scope.child_thread_id, meta)?;
            Ok(true)
        }
    }
}
