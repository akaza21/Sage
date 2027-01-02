//! Bounded foreground tail and incremental catch-up helpers for `ChatSearchIndex`.

use std::sync::atomic::Ordering;

use rusqlite::params;
use sage_core::error::AppResult;
use sage_core::sync::lock;

use crate::error::SqliteResultExt;
use crate::query::Query;

use super::schema::upsert_entries_in_tx;
use super::{
    CatchUpBatch, CatchUpProgress, ChatSearchIndex, ChatSearchWatermark, IndexedChatItem,
    MAX_CATCHUP_BATCH_ITEMS, MAX_FOREGROUND_TAIL_ITEMS,
};

pub(super) fn upsert_catchup_batch(
    index: &ChatSearchIndex,
    project_id: &str,
    cursor: ChatSearchWatermark,
    entries: &[IndexedChatItem],
) -> AppResult<()> {
    let mut conn = index.lock();
    let tx = conn.transaction().db()?;
    upsert_entries_in_tx(&tx, entries)?;
    let indexed_epoch = i64::try_from(cursor.indexed_epoch).unwrap_or(i64::MAX);
    tx.run(
        "INSERT INTO chat_search_watermarks(
           project_id, max_rowid, max_updated_at, max_edited_rowid, complete, indexed_epoch
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(project_id) DO UPDATE SET
           max_rowid = MAX(chat_search_watermarks.max_rowid, excluded.max_rowid),
           max_edited_rowid = CASE
             WHEN excluded.max_updated_at > chat_search_watermarks.max_updated_at
               THEN excluded.max_edited_rowid
             WHEN excluded.max_updated_at = chat_search_watermarks.max_updated_at
               THEN MAX(chat_search_watermarks.max_edited_rowid, excluded.max_edited_rowid)
             ELSE chat_search_watermarks.max_edited_rowid
           END,
           max_updated_at = MAX(chat_search_watermarks.max_updated_at, excluded.max_updated_at),
           complete = excluded.complete,
           indexed_epoch = excluded.indexed_epoch",
        params![
            project_id,
            cursor.max_rowid,
            cursor.max_updated_at,
            cursor.max_edited_rowid,
            i64::from(cursor.complete),
            indexed_epoch,
        ],
    )?;
    tx.commit().db()?;
    index.write_count.fetch_add(1, Ordering::Relaxed);
    lock(&index.synced_epochs).insert(
        project_id.to_owned(),
        (cursor.indexed_epoch, cursor.complete),
    );
    if !entries.is_empty() {
        index.forget_last_phrase();
    }
    Ok(())
}

pub(super) fn upsert_recent_tail(
    index: &ChatSearchIndex,
    project_id: &str,
    entries: &[IndexedChatItem],
    max_entries: usize,
) -> AppResult<usize> {
    let cap = max_entries.min(MAX_FOREGROUND_TAIL_ITEMS);
    let slice = &entries[..entries.len().min(cap)];
    if slice.is_empty() {
        return Ok(0);
    }
    let mut conn = index.lock();
    let tx = conn.transaction().db()?;
    upsert_entries_in_tx(&tx, slice)?;
    tx.commit().db()?;
    index.write_count.fetch_add(1, Ordering::Relaxed);
    lock(&index.synced_epochs).remove(project_id);
    index.forget_last_phrase();
    Ok(slice.len())
}

pub(super) fn run_incremental_catchup<F>(
    index: &ChatSearchIndex,
    project_id: &str,
    batch_limit: usize,
    target_epoch: u64,
    mut fetch_batch: F,
) -> AppResult<CatchUpProgress>
where
    F: FnMut(ChatSearchWatermark, usize) -> AppResult<CatchUpBatch>,
{
    if index.is_up_to_date(project_id, target_epoch)? {
        return Ok(CatchUpProgress {
            indexed_items: 0,
            complete: true,
            writes: 0,
        });
    }
    let current = index.watermark_state(project_id)?;
    let limit = batch_limit.clamp(1, MAX_CATCHUP_BATCH_ITEMS);
    let batch = fetch_batch(current, limit)?;
    let mut next = batch.next_watermark;
    next.complete = !batch.has_more;
    if next.complete {
        next.indexed_epoch = target_epoch;
    }
    let indexed_items = batch.entries.len();
    let watermark_changed = next.max_rowid != current.max_rowid
        || next.max_updated_at != current.max_updated_at
        || next.max_edited_rowid != current.max_edited_rowid
        || next.complete != current.complete;
    let writes = if !batch.entries.is_empty() || watermark_changed {
        upsert_catchup_batch(index, project_id, next, &batch.entries)?;
        1
    } else {
        index.mark_synced_for_epoch(project_id, target_epoch, next.complete);
        0
    };
    Ok(CatchUpProgress {
        indexed_items,
        complete: next.complete,
        writes,
    })
}
