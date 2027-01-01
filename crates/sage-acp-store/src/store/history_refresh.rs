use std::collections::HashMap;

use rusqlite::params;
use sage_core::{encoded_len::encoded_len, limits::LIMITS};

use crate::projection::{ItemContent, ItemProjection, SessionProjection, TurnProjection};
use sage_acp_protocol::{
    contract::SageRootId,
    intent::RewindTargets,
    lifecycle::{ItemLifecycle, ToolState, TurnState},
};

use super::{
    StoreError, StoredName,
    history_batch::{self, TurnUsageAndReasons},
    item_rows::{LoadedItems, PrevPage, TurnRow, decode_and_enrich_row, over_page, permission},
    projection_decode::ItemRow,
    rows::{FromRow, Rows},
};

type ReusableTurnMap<'a> = HashMap<&'a str, (&'a TurnProjection, usize)>;
type LiveTurnReuse<'a> = Option<(usize, &'a TurnProjection)>;
type LiveItemHeaderRow = (
    String,
    String,
    i64,
    i64,
    i64,
    String,
    Option<String>,
    Option<String>,
);
type AcceptedLiveItem<'a> = (String, String, Option<(&'a ItemProjection, usize)>);

pub(super) fn classify_reusable_turns<'a>(
    connection: &rusqlite::Connection,
    sessions: &[SessionProjection],
    rows: &'a [TurnRow],
    usage_and_reasons: &TurnUsageAndReasons,
    prev: Option<&PrevPage<'a>>,
) -> Result<(ReusableTurnMap<'a>, LiveTurnReuse<'a>), StoreError> {
    let Some(prev) = prev else {
        return Ok((HashMap::new(), None));
    };
    let prev_turns = prev.page.turns.as_slice();
    let prev_has_before_item = prev
        .page
        .next_cursor
        .as_ref()
        .is_some_and(|c| c.as_str().starts_with("v2:i:"));
    let prev_undo_turn = prev
        .page
        .session_surface
        .as_ref()
        .and_then(|s| s.undo_turn.as_ref());
    let mut prev_by_id: HashMap<&str, (usize, &'a TurnProjection)> =
        HashMap::with_capacity(prev_turns.len());
    for (idx, turn) in prev_turns.iter().enumerate() {
        prev_by_id.insert(turn.id.as_str(), (idx, turn));
    }

    let mut terminal_candidates: Vec<(&'a TurnRow, &'a TurnProjection, usize)> = Vec::new();
    let mut live_reuse: Option<(usize, &'a TurnProjection)> = None;
    let can_reuse_terminal =
        prev.sessions_and_children_unchanged && !prev.sizes.turn_bytes.is_empty();

    for (row_idx, row) in rows.iter().enumerate() {
        if row.item_before.is_some() {
            continue;
        }
        let Some(&(prev_idx, prev_turn)) = prev_by_id.get(row.id.as_str()) else {
            continue;
        };
        if prev_has_before_item && prev_idx + 1 == prev.sizes.turn_bytes.len() {
            continue;
        }
        if prev_turn.session_id.as_str() != row.session_id
            || prev_turn.runtime_epoch.get() as i64 != row.runtime_epoch
            || prev_turn.ordinal as i64 != row.ordinal
        {
            continue;
        }
        if row.terminal_at.is_none() {
            if prev_turn.terminal_at.is_none()
                && live_reuse.is_none()
                && !prev.sizes.live_item_bytes.is_empty()
            {
                live_reuse = Some((row_idx, prev_turn));
            }
            continue;
        }
        if !can_reuse_terminal {
            continue;
        }
        let Some(&cached_bytes) = prev.sizes.turn_bytes.get(prev_idx) else {
            continue;
        };
        if prev_turn.terminal_at != row.terminal_at
            || prev_turn.revision.get() as i64 != row.revision
            || prev_turn.updated_at != row.updated_at
            || prev_turn.access_mode.is_some()
            || prev_turn.has_file_checkpoint != row.has_file_checkpoint
            || TurnState::stored(&row.state)? != prev_turn.state
        {
            continue;
        }
        if prev_turn.usage.as_ref() != usage_and_reasons.usage.get(&row.id)
            || prev_turn.terminal_reason.as_ref() != usage_and_reasons.terminal_reasons.get(&row.id)
        {
            continue;
        }
        let latest_only_override = prev_undo_turn == Some(&prev_turn.id)
            && sessions
                .iter()
                .find(|s| s.id == prev_turn.session_id)
                .is_some_and(|s| s.capabilities.rewind.targets == RewindTargets::LatestTurn);
        if latest_only_override
            || prev_turn
                .browser_operations
                .as_slice()
                .iter()
                .any(|op| op.phase == "started")
            || has_mutable_terminal_item(prev_turn)
            || collaboration_state_changed(connection, prev_turn)?
        {
            continue;
        }
        terminal_candidates.push((row, prev_turn, cached_bytes));
    }

    let candidate_rows: Vec<&TurnRow> = terminal_candidates.iter().map(|(r, _, _)| *r).collect();
    let dirty = history_batch::dirty_fact_turns(
        connection,
        &candidate_rows,
        prev.page.projection_revision,
    )?;
    let reusable_terminal = terminal_candidates
        .into_iter()
        .filter(|(row, _, _)| !dirty.contains(&row.id))
        .map(|(row, turn, bytes)| (row.id.as_str(), (turn, bytes)))
        .collect();
    Ok((reusable_terminal, live_reuse))
}

fn collaboration_state_changed(
    connection: &rusqlite::Connection,
    turn: &TurnProjection,
) -> Result<bool, StoreError> {
    for item in turn.items.as_slice() {
        let ItemContent::Collaboration { agent_states, .. } = &item.content else {
            continue;
        };
        for (key, state) in agent_states.as_slice() {
            if super::child_transcript::settled::recorded_differs_from_shown(
                connection,
                item.id.as_str(),
                key.as_str(),
                state.as_str(),
            )? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn has_mutable_terminal_item(turn: &TurnProjection) -> bool {
    turn.items
        .as_slice()
        .iter()
        .any(|item| match &item.content {
            ItemContent::Collaboration { agent_states, .. } => agent_states
                .as_slice()
                .iter()
                .any(|(_, state)| matches!(state.as_str(), "running" | "pendingInit")),
            ItemContent::PermissionRequest { state, .. } => !state.is_terminal(),
            _ => false,
        })
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal incremental live-turn loader"
)]
pub(super) fn load_live_turn_incremental(
    connection: &rusqlite::Connection,
    turn: &TurnRow,
    prev_turn: &TurnProjection,
    prev_live_bytes: &[(String, usize)],
    project_roots: &[SageRootId],
    page_limit: usize,
    used: &mut usize,
    page_item_count: &mut usize,
) -> Result<LoadedItems, StoreError> {
    let remaining = (LIMITS.durable.history_page_items as usize).saturating_sub(*page_item_count);
    let headers: Vec<LiveItemHeaderRow> = connection.cached_rows(
        "SELECT i.id,i.kind,i.ordinal,i.revision,i.updated_at,i.lifecycle,i.tool_state,r.id
             FROM items i
             JOIN agent_sessions s ON s.id=i.session_id
             LEFT JOIN server_requests r
               ON i.kind='permissionRequest'
              AND r.kind IN ('permission','browserPermission','browserDeveloperPermission')
              AND r.project_id=i.project_id AND r.chat_id=i.chat_id
              AND r.session_id=i.session_id AND r.turn_id=i.turn_id
              AND r.runtime_epoch=i.runtime_epoch
              AND r.binding_digest=s.binding_digest
              AND r.external_request_id=i.external_item_id
             WHERE i.project_id=?1 AND i.chat_id=?2 AND i.session_id=?3 AND i.turn_id=?4
             ORDER BY i.ordinal DESC,i.id DESC LIMIT ?5",
        params![
            turn.project_id,
            turn.chat_id,
            turn.session_id,
            turn.id,
            remaining as i64 + 1,
        ],
    )?;

    let prev_items: HashMap<&str, &ItemProjection> = prev_turn
        .items
        .as_slice()
        .iter()
        .map(|item| (item.id.as_str(), item))
        .collect();
    let prev_sizes: HashMap<&str, usize> = prev_live_bytes
        .iter()
        .map(|(id, bytes)| (id.as_str(), *bytes))
        .collect();

    let mut accepted: Vec<AcceptedLiveItem<'_>> = Vec::with_capacity(headers.len());
    let mut previous_id: Option<&str> = None;
    let mut more = false;
    let mut diff_changed = false;
    let mut tool_changed = false;

    for (id, kind, ordinal, revision, updated_at, lifecycle, tool_state, req_id) in &headers {
        if previous_id == Some(id.as_str()) {
            return Err(StoreError::Corrupt("duplicate permission item link"));
        }
        previous_id = Some(id.as_str());
        if accepted.len() == remaining {
            more = true;
            break;
        }
        let reusable = if kind != "permissionRequest"
            && req_id.is_none()
            && let Some(&prev_item) = prev_items.get(id.as_str())
            && let Some(&bytes) = prev_sizes.get(id.as_str())
            && prev_item.ordinal as i64 == *ordinal
            && prev_item.revision.get() as i64 == *revision
            && prev_item.updated_at == *updated_at
            && ItemLifecycle::stored(lifecycle).ok() == Some(prev_item.lifecycle)
            && tool_state
                .as_deref()
                .map(ToolState::stored)
                .transpose()
                .ok()
                == Some(prev_item.tool_state)
        {
            Some((prev_item, bytes))
        } else {
            if kind == "fileChangeDiff" {
                diff_changed = true;
            } else if kind == "toolCall" {
                tool_changed = true;
            }
            None
        };
        accepted.push((id.clone(), kind.clone(), reusable));
    }

    let mut fetch_ids: Vec<&str> = Vec::new();
    for (id, kind, reusable) in &mut accepted {
        if diff_changed && kind == "toolCall" {
            *reusable = None;
        }
        if reusable.is_none() {
            fetch_ids.push(id.as_str());
        }
    }

    let mut fetched: HashMap<String, (ItemProjection, usize)> =
        HashMap::with_capacity(fetch_ids.len());
    if !fetch_ids.is_empty() {
        let sql = format!(
            "SELECT {},r.id,r.state,r.normalized_payload_json,r.kind
             FROM json_each(?1) ids
             JOIN items i ON i.id=ids.value
             JOIN agent_sessions s ON s.id=i.session_id
             LEFT JOIN server_requests r
               ON i.kind='permissionRequest'
              AND r.kind IN ('permission','browserPermission','browserDeveloperPermission')
              AND r.project_id=i.project_id AND r.chat_id=i.chat_id
              AND r.session_id=i.session_id AND r.turn_id=i.turn_id
              AND r.runtime_epoch=i.runtime_epoch
              AND r.binding_digest=s.binding_digest
              AND r.external_request_id=i.external_item_id",
            super::item_rows::item_columns_sql("i")
        );
        let ids_json = serde_json::json!(fetch_ids).to_string();
        let mut stmt = connection.prepare_cached(&sql)?;
        let mut rows = stmt.query([ids_json])?;
        while let Some(row) = rows.next()? {
            let item = ItemRow::from_row(row)?;
            let perm = permission(row, &item)?;
            let projection = decode_and_enrich_row(connection, turn, item, perm, project_roots)?;
            let raw_bytes = encoded_len(&projection)
                .map_err(|_| StoreError::Corrupt("item projection serialization"))?;
            fetched.insert(projection.id.as_str().to_owned(), (projection, raw_bytes));
        }
    }

    let mut items = Vec::with_capacity(accepted.len());
    let mut item_sizes = Vec::with_capacity(accepted.len());
    let mut items_bytes = 0_usize;
    let mut last_accepted_ordinal = None;
    let mut reused_items = 0_usize;
    for (id, _, reusable) in accepted {
        let (projection, raw_bytes, was_reused) = match reusable {
            Some((item, bytes)) => (item.clone(), bytes, true),
            None => {
                let (item, bytes) = fetched
                    .remove(&id)
                    .ok_or(StoreError::Corrupt("fetched item"))?;
                (item, bytes, false)
            }
        };
        let item_delta = raw_bytes + usize::from(!items.is_empty());
        if used.saturating_add(item_delta) > page_limit {
            more = true;
            break;
        }
        *used += item_delta;
        items_bytes += item_delta;
        *page_item_count += 1;
        if was_reused {
            reused_items += 1;
        }
        last_accepted_ordinal = Some(
            i64::try_from(projection.ordinal).map_err(|_| StoreError::Corrupt("item ordinal"))?,
        );
        item_sizes.push((projection.id.as_str().to_owned(), raw_bytes));
        items.push(projection);
    }

    if more && items.is_empty() {
        return Err(over_page(page_limit));
    }
    let more_before = more
        .then(|| last_accepted_ordinal.ok_or(StoreError::Corrupt("item cursor boundary")))
        .transpose()?;
    items.reverse();
    let enriched = if diff_changed || tool_changed || more {
        super::projection_decode::file_change_enrich::enrich_file_change_presentations(
            &mut items,
            &[],
        )
    } else {
        false
    };
    Ok(LoadedItems {
        items,
        items_bytes,
        item_sizes,
        enriched,
        more_before,
        reused_items,
    })
}
