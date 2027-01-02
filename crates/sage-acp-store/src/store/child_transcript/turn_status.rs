use rusqlite::{Transaction, params};
use sage_acp_protocol::{
    codex_protocol::{MAX_TURNS, encoded_envelope_bytes, encoded_turn_framing_bytes},
    intent::ExternalId,
    lifecycle::TurnState,
};

use super::binding::{SNAPSHOT_BUDGET, open_child_binding, store_error};
use super::incremental::{ChildMeta, load_turn_skeleton, turn_info};
use super::incremental_write::{
    bump_updated_at, ensure_normalized, mark_retention_limited, upsert_meta, upsert_stub_header,
};
use super::settled::{Observed, record_child_state, turn_state};
use crate::store::{AdapterStoreOwner, StoreError, store_error::require};

pub fn persist_turn_status_in(
    transaction: &Transaction<'_>,
    owner: &AdapterStoreOwner,
    child_thread_id: &ExternalId,
    child_turn_id: &ExternalId,
    status: TurnState,
    now_millis: i64,
) -> Result<bool, StoreError> {
    let (status, is_running) = match status {
        TurnState::Running => ("inProgress", true),
        TurnState::Completed => ("completed", false),
        TurnState::Interrupted | TurnState::Cancelled => ("interrupted", false),
        TurnState::Failed => ("failed", false),
        _ => return Err(StoreError::Conflict("childTurnStatus")),
    };
    let (scope, _) = open_child_binding(transaction, owner, child_thread_id)?;
    let meta_opt = ensure_normalized(transaction, &scope).map_err(store_error)?;
    let skeleton = load_turn_skeleton(
        transaction,
        &scope,
        meta_opt.is_some_and(|meta| meta.retention_limited),
    )
    .map_err(store_error)?;
    let turn = child_turn_id.as_str();
    record_child_state(
        transaction,
        &scope,
        &skeleton,
        Observed {
            turn,
            state: turn_state(status),
            ended_at: (!is_running).then_some(now_millis),
        },
        now_millis,
    )?;

    let existing_turn = match meta_opt {
        Some(_) => turn_info(transaction, &scope.child_thread_id, turn).map_err(store_error)?,
        None => None,
    };
    if let Some((_, current_status, _)) = existing_turn {
        if current_status == status || (is_running && current_status != "inProgress") {
            return Ok(false);
        }
        require(current_status == "inProgress", "childTurnStatus")?;
        let mut meta = meta_opt.ok_or(StoreError::Corrupt("childTranscript"))?;
        let old_frame = encoded_turn_framing_bytes(turn, &current_status)
            .map_err(|_| StoreError::Corrupt("childTranscript"))?;
        let new_frame = encoded_turn_framing_bytes(turn, status)
            .map_err(|_| StoreError::Corrupt("childTranscript"))?;
        let new_logical =
            (meta.logical_bytes as isize) + (new_frame as isize) - (old_frame as isize);
        if new_logical < 0 || new_logical as usize > SNAPSHOT_BUDGET {
            return mark_retention_limited(transaction, &scope, meta_opt, now_millis)
                .map_err(store_error);
        }
        transaction
            .prepare_cached(
                "UPDATE acp_child_thread_turns SET status=?3
                 WHERE native_child_thread_id=?1 AND turn_id=?2",
            )?
            .execute(params![scope.child_thread_id, turn, status])?;
        meta.logical_bytes = new_logical as usize;
        upsert_meta(transaction, &scope.child_thread_id, meta)?;
        bump_updated_at(transaction, &scope, now_millis).map_err(store_error)?;
        return Ok(true);
    }

    if meta_opt.is_some_and(|meta| meta.retention_limited) {
        return Ok(false);
    }
    let base_meta = match meta_opt {
        Some(meta) => meta,
        None => ChildMeta {
            retention_limited: false,
            turn_count: 0,
            item_count: 0,
            next_sequence: 1,
            logical_bytes: encoded_envelope_bytes(
                &scope.child_thread_id,
                &scope.parent_thread_id,
                false,
            )
            .map_err(|_| StoreError::Corrupt("childTranscript"))?,
        },
    };
    let turn_delta = encoded_turn_framing_bytes(turn, status)
        .map_err(|_| StoreError::Corrupt("childTranscript"))?
        + usize::from(base_meta.turn_count > 0);
    let new_logical = base_meta.logical_bytes.saturating_add(turn_delta);
    if base_meta.turn_count >= MAX_TURNS || new_logical > SNAPSHOT_BUDGET {
        return mark_retention_limited(transaction, &scope, meta_opt, now_millis)
            .map_err(store_error);
    }
    if meta_opt.is_none() {
        upsert_stub_header(transaction, &scope, false, now_millis, true).map_err(store_error)?;
    }
    transaction
        .prepare_cached(
            "INSERT INTO acp_child_thread_turns
             (native_child_thread_id, turn_ordinal, turn_id, status, item_count)
             VALUES (?1, ?2, ?3, ?4, 0)",
        )?
        .execute(params![
            scope.child_thread_id,
            base_meta.turn_count as i64,
            turn,
            status,
        ])?;
    let updated_meta = ChildMeta {
        turn_count: base_meta.turn_count + 1,
        logical_bytes: new_logical,
        ..base_meta
    };
    upsert_meta(transaction, &scope.child_thread_id, updated_meta)?;
    if meta_opt.is_some() {
        bump_updated_at(transaction, &scope, now_millis).map_err(store_error)?;
    }
    Ok(true)
}
