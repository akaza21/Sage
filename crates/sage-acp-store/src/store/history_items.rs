use rusqlite::params;
use sage_core::{encoded_len::encoded_len, limits::LIMITS};

use crate::projection::{SessionProjection, TurnProjection};
use sage_acp_protocol::{
    contract::{BoundedVec, SageChatId, SageProjectId, SageRootId},
    intent::PageCursor,
};

use super::{
    StoreError, history_activities,
    history_batch::{TurnBatchMeta, TurnUsageAndReasons, project_turn},
    history_cursor, history_refresh,
    item_rows::{
        LoadedItems, PageSizeCache, PermissionLink, PrevPage, TurnRow, batched_items_sql,
        decode_and_enrich_row, encode_item_turn_specs, measure_live_items, over_page, permission,
    },
    projection_decode::ItemRow,
    rows::FromRow,
};

const CURSOR_JSON_RESERVE: usize = 514;
const EMPTY_TURNS_JSON_BYTES: usize = 2;

pub(super) struct HistorySlice {
    pub(super) turns: Vec<TurnProjection>,
    pub(super) next_cursor: Option<PageCursor>,
    pub(super) sizes: PageSizeCache,
}

pub(super) struct HistoryLoad<'a> {
    pub(super) connection: &'a rusqlite::Connection,
    pub(super) project: &'a SageProjectId,
    pub(super) chat: &'a SageChatId,
    pub(super) sessions: &'a [SessionProjection],
    pub(super) rows: &'a [TurnRow],
    pub(super) has_more_turns: bool,
    pub(super) project_roots: &'a [SageRootId],
    pub(super) base_page_bytes: usize,
    pub(super) prev: Option<PrevPage<'a>>,
}

struct SliceBudget {
    limit: usize,
    used: usize,
    item_count: usize,
}

pub(super) fn load(input: HistoryLoad<'_>) -> Result<HistorySlice, StoreError> {
    let HistoryLoad {
        connection,
        project,
        chat,
        sessions,
        rows,
        has_more_turns,
        project_roots,
        base_page_bytes,
        prev,
    } = input;
    let max_items = LIMITS.durable.history_page_items as usize;
    let mut budget = SliceBudget {
        limit: LIMITS.durable.history_page_bytes as usize,
        used: base_page_bytes
            .checked_add(CURSOR_JSON_RESERVE)
            .ok_or(StoreError::Corrupt("history page bytes"))?,
        item_count: 0,
    };
    let mut usage_and_reasons =
        TurnUsageAndReasons::load(connection, project.as_str(), chat.as_str(), rows)?;
    let (reusable_terminal, live_reuse) = history_refresh::classify_reusable_turns(
        connection,
        sessions,
        rows,
        &usage_and_reasons,
        prev.as_ref(),
    )?;

    let uncached_rows: Vec<&TurnRow> = rows
        .iter()
        .filter(|row| !reusable_terminal.contains_key(row.id.as_str()))
        .collect();
    let mut batch_meta =
        TurnBatchMeta::load(connection, project.as_str(), chat.as_str(), &uncached_rows)?;
    let mut activities = history_activities::load_activities(connection, &uncached_rows)?;

    let batch_item_rows: Vec<(usize, &TurnRow)> = rows
        .iter()
        .enumerate()
        .filter(|(idx, row)| {
            !reusable_terminal.contains_key(row.id.as_str())
                && live_reuse.as_ref().is_none_or(|(li, _)| *li != *idx)
        })
        .collect();
    let batch_sql = batched_items_sql();
    let mut batch_stmt = (!batch_item_rows.is_empty())
        .then(|| connection.prepare_cached(&batch_sql))
        .transpose()?;
    let specs_json = encode_item_turn_specs(&batch_item_rows);
    let mut batch_cursor = batch_stmt
        .as_mut()
        .map(|stmt| {
            Ok::<_, rusqlite::Error>(BatchedItemsCursor {
                rows: stmt.query(params![
                    specs_json,
                    project.as_str(),
                    chat.as_str(),
                    max_items as i64 + 1,
                ])?,
                pending: None,
            })
        })
        .transpose()?;

    let mut turns = Vec::with_capacity(rows.len());
    let mut turn_bytes = Vec::with_capacity(rows.len());
    let mut live_item_bytes = Vec::new();
    let mut next_cursor = None;

    for (row_idx, row) in rows.iter().enumerate() {
        if budget.item_count == max_items {
            break;
        }
        let mut fallback_single = false;
        if let Some((cached_turn, cached_bytes)) = reusable_terminal.get(row.id.as_str()) {
            let turn_delta = *cached_bytes + usize::from(!turns.is_empty());
            let cached_items = cached_turn.items.as_slice().len();
            if budget.item_count + cached_items <= max_items
                && budget.used.saturating_add(turn_delta) <= budget.limit
            {
                budget.used += turn_delta;
                budget.item_count += cached_items;
                turns.push((*cached_turn).clone());
                turn_bytes.push(*cached_bytes);
                continue;
            }
            fallback_single = true;
        }

        let mut turn = if fallback_single {
            let mut single_meta =
                TurnBatchMeta::load(connection, project.as_str(), chat.as_str(), &[row])?;
            let mut single_act = history_activities::load_activities(connection, &[row])?;
            project_turn(
                connection,
                row,
                sessions,
                single_act.remove(&row.id).unwrap_or_default(),
                &mut single_meta,
                &mut usage_and_reasons,
            )?
        } else {
            let activity = activities.remove(&row.id).unwrap_or_default();
            project_turn(
                connection,
                row,
                sessions,
                activity,
                &mut batch_meta,
                &mut usage_and_reasons,
            )?
        };
        let empty_bytes =
            encoded_len(&turn).map_err(|_| StoreError::Corrupt("turn projection serialization"))?;
        let turn_delta = empty_bytes + usize::from(!turns.is_empty());
        if budget.used.saturating_add(turn_delta) > budget.limit {
            break;
        }
        budget.used += turn_delta;

        let loaded = if fallback_single {
            load_single_turn_items(connection, row, project_roots, &mut budget)?
        } else if let Some((li, prev_live)) = live_reuse
            && li == row_idx
            && let Some(prev_ref) = prev.as_ref()
        {
            history_refresh::load_live_turn_incremental(
                connection,
                row,
                prev_live,
                &prev_ref.sizes.live_item_bytes,
                project_roots,
                budget.limit,
                &mut budget.used,
                &mut budget.item_count,
            )?
        } else if let Some(cursor) = batch_cursor.as_mut() {
            load_turn_items_from_cursor(
                connection,
                row,
                row_idx,
                cursor,
                project_roots,
                &mut budget,
            )?
        } else {
            load_single_turn_items(connection, row, project_roots, &mut budget)?
        };

        let capture_live = row.terminal_at.is_none() && loaded.more_before.is_none();
        turn.items = BoundedVec::new("historyPageItems", loaded.items)
            .map_err(|_| StoreError::Corrupt("item page bound"))?;
        let final_bytes = if loaded.enriched {
            encoded_len(&turn).map_err(|_| StoreError::Corrupt("turn projection serialization"))?
        } else {
            empty_bytes + loaded.items_bytes
        };
        if capture_live {
            live_item_bytes = if loaded.enriched {
                measure_live_items(turn.items.as_slice())?
            } else {
                loaded.item_sizes
            };
        }
        turns.push(turn);
        turn_bytes.push(final_bytes);
        if let Some(before) = loaded.more_before {
            next_cursor = Some(history_cursor::before_item(project, chat, row, before)?);
            break;
        }
    }
    if next_cursor.is_none() && (has_more_turns || turns.len() < rows.len()) {
        let last = turns
            .len()
            .checked_sub(1)
            .ok_or_else(|| over_page(budget.limit))?;
        next_cursor = Some(history_cursor::after_turn(project, chat, &rows[last])?);
    }
    let turns_bytes = EMPTY_TURNS_JSON_BYTES
        + turn_bytes.iter().sum::<usize>()
        + turn_bytes.len().saturating_sub(1);
    Ok(HistorySlice {
        turns,
        next_cursor,
        sizes: PageSizeCache {
            turns_bytes,
            turn_bytes,
            live_item_bytes,
        },
    })
}

struct BatchedItemsCursor<'stmt> {
    rows: rusqlite::Rows<'stmt>,
    pending: Option<(usize, ItemRow, Option<PermissionLink>)>,
}

impl BatchedItemsCursor<'_> {
    fn next_for(
        &mut self,
        turn_idx: usize,
    ) -> Result<Option<(ItemRow, Option<PermissionLink>)>, StoreError> {
        if let Some((idx, _, _)) = &self.pending {
            if *idx == turn_idx {
                return Ok(self.pending.take().map(|(_, item, perm)| (item, perm)));
            }
            if *idx > turn_idx {
                return Ok(None);
            }
            self.pending = None;
        }
        while let Some(row) = self.rows.next()? {
            let idx = usize::try_from(row.get::<_, i64>(24)?)
                .map_err(|_| StoreError::Corrupt("item turn index"))?;
            if idx < turn_idx {
                continue;
            }
            let item = ItemRow::from_row(row)?;
            let perm = permission(row, &item)?;
            if idx == turn_idx {
                return Ok(Some((item, perm)));
            }
            self.pending = Some((idx, item, perm));
            return Ok(None);
        }
        Ok(None)
    }
}

fn load_turn_items_from_cursor(
    connection: &rusqlite::Connection,
    turn: &TurnRow,
    turn_idx: usize,
    cursor: &mut BatchedItemsCursor<'_>,
    project_roots: &[SageRootId],
    budget: &mut SliceBudget,
) -> Result<LoadedItems, StoreError> {
    let remaining = (LIMITS.durable.history_page_items as usize).saturating_sub(budget.item_count);
    let mut items = Vec::new();
    let mut item_sizes = Vec::new();
    let mut items_bytes = 0_usize;
    let mut previous_id: Option<String> = None;
    let mut last_accepted_ordinal = None;
    let mut more = false;
    let capture_sizes = turn.terminal_at.is_none();

    while let Some((item, perm)) = cursor.next_for(turn_idx)? {
        if previous_id.as_deref() == Some(item.id.as_str()) {
            return Err(StoreError::Corrupt("duplicate permission item link"));
        }
        previous_id = Some(item.id.clone());
        if items.len() == remaining {
            more = true;
            break;
        }
        let projection = decode_and_enrich_row(connection, turn, item, perm, project_roots)?;
        let raw_bytes = encoded_len(&projection)
            .map_err(|_| StoreError::Corrupt("item projection serialization"))?;
        let item_delta = raw_bytes + usize::from(!items.is_empty());
        if budget.used.saturating_add(item_delta) > budget.limit {
            more = true;
            break;
        }
        budget.used += item_delta;
        items_bytes += item_delta;
        budget.item_count += 1;
        last_accepted_ordinal = Some(
            i64::try_from(projection.ordinal).map_err(|_| StoreError::Corrupt("item ordinal"))?,
        );
        if capture_sizes {
            item_sizes.push((projection.id.as_str().to_owned(), raw_bytes));
        }
        items.push(projection);
    }
    if more && items.is_empty() {
        return Err(over_page(budget.limit));
    }
    let more_before = more
        .then(|| last_accepted_ordinal.ok_or(StoreError::Corrupt("item cursor boundary")))
        .transpose()?;
    items.reverse();
    let trailing = match turn.item_before {
        Some(from_ordinal) => super::item_rows::load_turn_file_tool_context(
            connection,
            &super::item_rows::TurnItemScope {
                project_id: &turn.project_id,
                chat_id: &turn.chat_id,
                session_id: &turn.session_id,
                turn_id: &turn.id,
            },
            Some(from_ordinal),
            super::item_rows::CROSS_PAGE_DIFF_LOOKAHEAD,
            project_roots,
        )?,
        None => Vec::new(),
    };
    let enriched = super::projection_decode::file_change_enrich::enrich_file_change_presentations(
        &mut items, &trailing,
    );
    Ok(LoadedItems {
        items,
        items_bytes,
        item_sizes,
        enriched,
        more_before,
    })
}

fn load_single_turn_items(
    connection: &rusqlite::Connection,
    turn: &TurnRow,
    project_roots: &[SageRootId],
    budget: &mut SliceBudget,
) -> Result<LoadedItems, StoreError> {
    let remaining = (LIMITS.durable.history_page_items as usize).saturating_sub(budget.item_count);
    let sql = batched_items_sql();
    let specs_json = encode_item_turn_specs(&[(0, turn)]);
    let mut stmt = connection.prepare_cached(&sql)?;
    let mut cursor = BatchedItemsCursor {
        rows: stmt.query(params![
            specs_json,
            turn.project_id,
            turn.chat_id,
            remaining as i64 + 1
        ])?,
        pending: None,
    };
    load_turn_items_from_cursor(connection, turn, 0, &mut cursor, project_roots, budget)
}
