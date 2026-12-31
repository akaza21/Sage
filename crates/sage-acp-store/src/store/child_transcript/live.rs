use rusqlite::{Transaction, params};
use sage_acp_protocol::{
    codex_protocol::{
        ChildItem, MAX_ITEMS, MAX_TURNS, encoded_envelope_bytes, encoded_item_bytes,
        encoded_turn_framing_bytes,
    },
    lifecycle::ToolState,
};

use super::ChildTranscriptScope;
use super::binding::{SNAPSHOT_BUDGET, open_child_binding, store_error};
use super::incremental::{
    ChildMeta, has_item_anywhere, load_item, load_turn_skeleton, role_to_str, turn_info,
};
use super::incremental_write::{
    bump_updated_at, ensure_normalized, mark_retention_limited, upsert_meta, upsert_stub_header,
};
use super::settled::{Observed, record_child_state};
use crate::store::{AdapterStoreOwner, ChildLiveItemCommand, StoreError};

pub use super::turn_status::persist_turn_status_in;

/// A changed child snapshot advances the chat's child projection epoch (its
/// newest live `updated_at`, see `child_projection_epoch`). It moves the
/// parent projection revision, the optimistic-concurrency token of user
/// actions, only when the child's recorded state changes what an ended spawn
/// turn's row shows (see `settled`). Duplicates stay silent.
pub fn persist_live_item_in(
    transaction: &Transaction<'_>,
    owner: &AdapterStoreOwner,
    command: &ChildLiveItemCommand,
) -> Result<bool, StoreError> {
    let (scope, recorded_turn) = open_child_binding(transaction, owner, &command.child_thread_id)?;
    let meta_opt = ensure_normalized(transaction, &scope).map_err(store_error)?;
    let turn = command.child_turn_id.as_str();
    let existing_turn = match meta_opt {
        Some(_) => turn_info(transaction, &scope.child_thread_id, turn).map_err(store_error)?,
        None => None,
    };
    if recorded_turn.as_deref() != Some(turn) && existing_turn.is_none() {
        let skeleton = load_turn_skeleton(
            transaction,
            &scope,
            meta_opt.is_some_and(|meta| meta.retention_limited),
        )
        .map_err(store_error)?;
        record_child_state(
            transaction,
            &scope,
            &skeleton,
            Observed {
                turn,
                state: "running",
                ended_at: None,
            },
            command.now_millis,
        )?;
    }
    if meta_opt.is_some_and(|meta| meta.retention_limited)
        && !has_item_anywhere(
            transaction,
            &scope.child_thread_id,
            command.item_id.as_str(),
        )?
    {
        transaction.execute(
            "UPDATE acp_child_thread_transcripts SET updated_at=MAX(updated_at,?2)
             WHERE native_child_thread_id=?1",
            params![scope.child_thread_id, command.now_millis],
        )?;
        return Ok(false);
    }
    apply_live_item_incremental(transaction, &scope, meta_opt, existing_turn, command)
}

fn apply_live_item_incremental(
    transaction: &Transaction<'_>,
    scope: &ChildTranscriptScope,
    meta_opt: Option<ChildMeta>,
    existing_turn: Option<(i64, String, usize)>,
    command: &ChildLiveItemCommand,
) -> Result<bool, StoreError> {
    let turn = command.child_turn_id.as_str();
    let item_id = command.item_id.as_str();
    let existing_item = if existing_turn.is_some() {
        load_item(transaction, &scope.child_thread_id, turn, item_id).map_err(store_error)?
    } else {
        None
    };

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

    if let Some((held, old_bytes)) = existing_item {
        let settled = held.lifecycle.is_terminal() && !command.lifecycle.is_terminal();
        let next = ChildItem {
            id: item_id.to_owned(),
            role: command.role.or(held.role),
            observed_sequence: held.observed_sequence.or(Some(base_meta.next_sequence)),
            lifecycle: command.lifecycle,
            tool_state: command.tool_state,
            payload: command.payload.clone(),
        };
        if settled || held == next {
            return Ok(false);
        }
        let new_bytes =
            encoded_item_bytes(&next).map_err(|_| StoreError::Corrupt("childTranscript"))?;
        let new_logical =
            (base_meta.logical_bytes as isize) + (new_bytes as isize) - (old_bytes as isize);
        if new_logical < 0 || new_logical as usize > SNAPSHOT_BUDGET {
            return mark_retention_limited(transaction, scope, meta_opt, command.now_millis)
                .map_err(store_error);
        }
        let payload_json = serde_json::to_string(&next.payload)
            .map_err(|_| StoreError::Corrupt("childTranscript"))?;
        transaction
            .prepare_cached(
                "UPDATE acp_child_thread_items
                 SET role=?4, observed_sequence=?5, lifecycle=?6, tool_state=?7,
                     payload_json=?8, encoded_bytes=?9
                 WHERE native_child_thread_id=?1 AND turn_id=?2 AND item_id=?3",
            )?
            .execute(params![
                scope.child_thread_id,
                turn,
                item_id,
                role_to_str(next.role),
                next.observed_sequence.map(|v| v as i64),
                next.lifecycle.as_str(),
                next.tool_state.map(ToolState::as_str),
                payload_json,
                new_bytes as i64,
            ])?;
        let mut updated_meta = base_meta;
        updated_meta.logical_bytes = new_logical as usize;
        if held.observed_sequence.is_none() {
            updated_meta.next_sequence = updated_meta.next_sequence.saturating_add(1);
        }
        if updated_meta.logical_bytes != base_meta.logical_bytes
            || updated_meta.next_sequence != base_meta.next_sequence
        {
            upsert_meta(transaction, &scope.child_thread_id, updated_meta)?;
        }
        bump_updated_at(transaction, scope, command.now_millis).map_err(store_error)?;
        return Ok(true);
    }

    let is_new_turn = existing_turn.is_none();
    if (is_new_turn && base_meta.turn_count >= MAX_TURNS) || base_meta.item_count >= MAX_ITEMS {
        return mark_retention_limited(transaction, scope, meta_opt, command.now_millis)
            .map_err(store_error);
    }
    let next = ChildItem {
        id: item_id.to_owned(),
        role: command.role,
        observed_sequence: Some(base_meta.next_sequence),
        lifecycle: command.lifecycle,
        tool_state: command.tool_state,
        payload: command.payload.clone(),
    };
    let new_item_bytes =
        encoded_item_bytes(&next).map_err(|_| StoreError::Corrupt("childTranscript"))?;
    let turn_delta = if is_new_turn {
        encoded_turn_framing_bytes(turn, "inProgress")
            .map_err(|_| StoreError::Corrupt("childTranscript"))?
            + usize::from(base_meta.turn_count > 0)
    } else {
        0
    };
    let turn_item_count = existing_turn.as_ref().map_or(0, |(_, _, count)| *count);
    let item_delta = new_item_bytes + usize::from(turn_item_count > 0);
    let new_logical = base_meta
        .logical_bytes
        .saturating_add(turn_delta)
        .saturating_add(item_delta);
    if new_logical > SNAPSHOT_BUDGET {
        return mark_retention_limited(transaction, scope, meta_opt, command.now_millis)
            .map_err(store_error);
    }

    if meta_opt.is_none() {
        upsert_stub_header(transaction, scope, false, command.now_millis, true)
            .map_err(store_error)?;
    }
    if is_new_turn {
        transaction
            .prepare_cached(
                "INSERT INTO acp_child_thread_turns
                 (native_child_thread_id, turn_ordinal, turn_id, status, item_count)
                 VALUES (?1, ?2, ?3, 'inProgress', 1)",
            )?
            .execute(params![
                scope.child_thread_id,
                base_meta.turn_count as i64,
                turn
            ])?;
    } else {
        transaction
            .prepare_cached(
                "UPDATE acp_child_thread_turns SET item_count = item_count + 1
                 WHERE native_child_thread_id=?1 AND turn_id=?2",
            )?
            .execute(params![scope.child_thread_id, turn])?;
    }
    let payload_json =
        serde_json::to_string(&next.payload).map_err(|_| StoreError::Corrupt("childTranscript"))?;
    transaction
        .prepare_cached(
            "INSERT INTO acp_child_thread_items
             (native_child_thread_id, turn_id, item_id, item_ordinal, role,
              observed_sequence, lifecycle, tool_state, payload_json, encoded_bytes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )?
        .execute(params![
            scope.child_thread_id,
            turn,
            item_id,
            turn_item_count as i64,
            role_to_str(next.role),
            next.observed_sequence.map(|v| v as i64),
            next.lifecycle.as_str(),
            next.tool_state.map(ToolState::as_str),
            payload_json,
            new_item_bytes as i64,
        ])?;
    let updated_meta = ChildMeta {
        retention_limited: base_meta.retention_limited,
        turn_count: base_meta.turn_count + usize::from(is_new_turn),
        item_count: base_meta.item_count + 1,
        next_sequence: base_meta.next_sequence.saturating_add(1),
        logical_bytes: new_logical,
    };
    upsert_meta(transaction, &scope.child_thread_id, updated_meta)?;
    if meta_opt.is_some() {
        bump_updated_at(transaction, scope, command.now_millis).map_err(store_error)?;
    }
    Ok(true)
}
