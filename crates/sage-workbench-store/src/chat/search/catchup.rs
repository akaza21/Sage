//! Bounded foreground tail and incremental equal-ms catch-up indexing for chat search (#1427).

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::{
    chat_search_index::{
        CatchUpBatch, CatchUpProgress, ChatSearchWatermark, IndexedChatItem,
        MAX_CATCHUP_BATCH_ITEMS, MAX_FOREGROUND_TAIL_ITEMS, advance_equal_ms_cursor,
    },
    database::Database,
    error::SqliteResultExt,
    query::Query,
};

use super::{Deadline, decode_primary_text};

const FOREGROUND_TAIL_BUDGET: Duration = Duration::from_millis(25);

const EDITED_ITEMS_PAGE_SQL: &str =
    "SELECT rowid, id, chat_id, session_id, turn_id, created_at, ordinal, payload_json, updated_at
     FROM items
     WHERE project_id = ?1 AND rowid <= ?2
       AND (updated_at > ?3 OR (updated_at = ?3 AND rowid > ?4))
       AND origin = 'primary' AND kind IN ('text', 'userPrompt')
     ORDER BY updated_at ASC, rowid ASC
     LIMIT ?5";

const CREATED_ITEMS_ASC_SQL: &str =
    "SELECT rowid, id, chat_id, session_id, turn_id, created_at, ordinal, payload_json, updated_at
     FROM items
     WHERE project_id = ?1 AND rowid > ?2
       AND origin = 'primary' AND kind IN ('text', 'userPrompt')
     ORDER BY rowid ASC
     LIMIT ?3";

const CREATED_ITEMS_TAIL_DESC_SQL: &str =
    "SELECT rowid, id, chat_id, session_id, turn_id, created_at, ordinal, payload_json, updated_at
     FROM items
     WHERE project_id = ?1 AND rowid > ?2
       AND origin = 'primary' AND kind IN ('text', 'userPrompt')
     ORDER BY rowid DESC
     LIMIT ?3";

struct RawItemRow {
    rowid: i64,
    updated_at: i64,
    entry: Option<IndexedChatItem>,
}

fn target_epoch(database: &Database) -> u64 {
    database
        .items_change_epoch()
        .max(database.write_generation())
}

fn read_raw_items(
    mut rows: rusqlite::Rows<'_>,
    project_id: &str,
    deadline: Option<Deadline<'_>>,
) -> AppResult<Vec<RawItemRow>> {
    let mut out = Vec::new();
    while let Some(row) = match deadline {
        Some(limit) => limit.read(rows.next())?,
        None => rows.next().db()?,
    } {
        let rowid: i64 = row.get(0).db()?;
        let chat_id: String = row.get(2).db()?;
        let payload: String = row.get(7).db()?;
        let updated_at: i64 = row.get(8).db()?;
        let entry = match decode_primary_text(&payload) {
            Some(content) => Some(IndexedChatItem {
                item_id: row.get(1).db()?,
                project_id: project_id.to_owned(),
                chat_id,
                session_id: row.get(3).db()?,
                turn_id: row.get(4).db()?,
                created_at: row.get(5).db()?,
                ordinal: row.get(6).db()?,
                content,
            }),
            None => {
                tracing::warn!(chat_id = %chat_id, "Chat search skipped undecodable primary text payload");
                None
            }
        };
        out.push(RawItemRow {
            rowid,
            updated_at,
            entry,
        });
    }
    Ok(out)
}

fn fetch_edited_items(
    connection: &Connection,
    project_id: &str,
    cursor: ChatSearchWatermark,
    limit: usize,
    deadline: Option<Deadline<'_>>,
) -> AppResult<Vec<RawItemRow>> {
    if cursor.max_rowid <= 0 || limit == 0 {
        return Ok(Vec::new());
    }
    let mut stmt = connection.prepare_cached(EDITED_ITEMS_PAGE_SQL).db()?;
    let rows = stmt
        .query(params![
            project_id,
            cursor.max_rowid,
            cursor.max_updated_at,
            cursor.max_edited_rowid,
            limit as i64,
        ])
        .db()?;
    read_raw_items(rows, project_id, deadline)
}

fn fetch_created_items(
    connection: &Connection,
    project_id: &str,
    after_rowid: i64,
    limit: usize,
    descending: bool,
    deadline: Option<Deadline<'_>>,
) -> AppResult<Vec<RawItemRow>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let sql = if descending {
        CREATED_ITEMS_TAIL_DESC_SQL
    } else {
        CREATED_ITEMS_ASC_SQL
    };
    let mut stmt = connection.prepare_cached(sql).db()?;
    let rows = stmt
        .query(params![project_id, after_rowid, limit as i64])
        .db()?;
    read_raw_items(rows, project_id, deadline)
}

/// Runs one bounded incremental catch-up batch for `project_id` on a pooled
/// reader connection, advancing the equal-millisecond-safe edit & creation
/// watermark without blocking foreground queries (#1427).
pub(super) fn catchup_project_step(
    database: &Database,
    project_id: &str,
    batch_limit: usize,
) -> AppResult<CatchUpProgress> {
    let epoch = target_epoch(database);
    let limit = batch_limit.clamp(1, MAX_CATCHUP_BATCH_ITEMS);
    database
        .chat_search_index()
        .run_incremental_catchup(project_id, limit, epoch, |cursor, cap| {
            let connection = database.read_connection();
            fetch_catchup_batch(&connection, project_id, cursor, cap)
        })
}

pub(super) fn catchup_project_to_completion(
    database: &Database,
    project_id: &str,
    batch_limit: usize,
    cancel: Option<&Arc<AtomicBool>>,
) -> AppResult<CatchUpProgress> {
    let mut total = CatchUpProgress::default();
    loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return Ok(total);
        }
        let step = catchup_project_step(database, project_id, batch_limit)?;
        total.indexed_items = total.indexed_items.saturating_add(step.indexed_items);
        total.writes = total.writes.saturating_add(step.writes);
        total.complete = step.complete;
        if step.complete {
            return Ok(total);
        }
    }
}

fn fetch_catchup_batch(
    connection: &Connection,
    project_id: &str,
    cursor: ChatSearchWatermark,
    limit: usize,
) -> AppResult<CatchUpBatch> {
    let mut next = cursor;
    let mut entries = Vec::with_capacity(limit);

    let mut edited = fetch_edited_items(connection, project_id, cursor, limit + 1, None)?;
    let more_edited = edited.len() > limit;
    if more_edited {
        edited.truncate(limit);
    }
    for row in edited {
        let (u, r) = advance_equal_ms_cursor(
            (next.max_updated_at, next.max_edited_rowid),
            (row.updated_at, row.rowid),
        );
        next.max_updated_at = u;
        next.max_edited_rowid = r;
        if let Some(entry) = row.entry {
            entries.push(entry);
        }
    }
    if more_edited {
        return Ok(CatchUpBatch {
            entries,
            next_watermark: next,
            has_more: true,
        });
    }

    let remaining = limit.saturating_sub(entries.len());
    if remaining == 0 {
        let has_more_created: bool = connection.value(
            "SELECT EXISTS(
               SELECT 1 FROM items
               WHERE project_id = ?1 AND rowid > ?2
                 AND origin = 'primary' AND kind IN ('text', 'userPrompt')
             )",
            params![project_id, next.max_rowid],
        )?;
        return Ok(CatchUpBatch {
            entries,
            next_watermark: next,
            has_more: has_more_created,
        });
    }

    let mut created = fetch_created_items(
        connection,
        project_id,
        next.max_rowid,
        remaining + 1,
        false,
        None,
    )?;
    let has_more = created.len() > remaining;
    if has_more {
        created.truncate(remaining);
    }
    for row in created {
        next.max_rowid = next.max_rowid.max(row.rowid);
        let (u, r) = advance_equal_ms_cursor(
            (next.max_updated_at, next.max_edited_rowid),
            (row.updated_at, row.rowid),
        );
        next.max_updated_at = u;
        next.max_edited_rowid = r;
        if let Some(entry) = row.entry {
            entries.push(entry);
        }
    }
    Ok(CatchUpBatch {
        entries,
        next_watermark: next,
        has_more,
    })
}

/// Reconciles only a bounded recent tail on the foreground search path so
/// cold indexes or large backlogs never stall interactive search (#1427).
/// Returns `Ok(true)` when the project is fully caught up and `Ok(false)` when
/// background catch-up is still needed (`SearchedTexts::Indexing`).
pub(super) fn reconcile_foreground_tail(
    database: &Database,
    connection: &Connection,
    project_id: &str,
    deadline: Deadline<'_>,
) -> AppResult<bool> {
    let index = database.chat_search_index();
    let epoch = target_epoch(database);
    if index.is_up_to_date(project_id, epoch)? {
        return Ok(true);
    }
    let tail_deadline = Deadline {
        until: deadline.until.min(Instant::now() + FOREGROUND_TAIL_BUDGET),
        cancel: deadline.cancel,
    };
    let current = index.watermark_state(project_id)?;
    let probe = MAX_FOREGROUND_TAIL_ITEMS + 1;
    let edited =
        match fetch_edited_items(connection, project_id, current, probe, Some(tail_deadline)) {
            Ok(rows) => rows,
            Err(_) if deadline.check().is_ok() => return Ok(false),
            Err(err) => return Err(err),
        };
    let created = match fetch_created_items(
        connection,
        project_id,
        current.max_rowid,
        probe,
        true,
        Some(tail_deadline),
    ) {
        Ok(rows) => rows,
        Err(_) if deadline.check().is_ok() => return Ok(false),
        Err(err) => return Err(err),
    };

    let fits_completely = edited.len() <= MAX_FOREGROUND_TAIL_ITEMS
        && created.len() <= MAX_FOREGROUND_TAIL_ITEMS
        && edited.len() + created.len() <= MAX_FOREGROUND_TAIL_ITEMS;

    if fits_completely {
        let mut next = current;
        next.complete = true;
        next.indexed_epoch = epoch;
        let mut entries = Vec::with_capacity(edited.len() + created.len());
        for row in edited {
            let (u, r) = advance_equal_ms_cursor(
                (next.max_updated_at, next.max_edited_rowid),
                (row.updated_at, row.rowid),
            );
            next.max_updated_at = u;
            next.max_edited_rowid = r;
            if let Some(entry) = row.entry {
                entries.push(entry);
            }
        }
        for row in created.into_iter().rev() {
            next.max_rowid = next.max_rowid.max(row.rowid);
            let (u, r) = advance_equal_ms_cursor(
                (next.max_updated_at, next.max_edited_rowid),
                (row.updated_at, row.rowid),
            );
            next.max_updated_at = u;
            next.max_edited_rowid = r;
            if let Some(entry) = row.entry {
                entries.push(entry);
            }
        }
        let watermark_changed = next.max_rowid != current.max_rowid
            || next.max_updated_at != current.max_updated_at
            || next.max_edited_rowid != current.max_edited_rowid
            || next.complete != current.complete;
        if !entries.is_empty() || watermark_changed {
            index.upsert_catchup_batch(project_id, next, &entries)?;
        } else {
            index.mark_synced_for_epoch(project_id, epoch, true);
        }
        return Ok(true);
    }

    let mut tail_entries = Vec::with_capacity(MAX_FOREGROUND_TAIL_ITEMS);
    for row in created.into_iter().chain(edited) {
        if tail_entries.len() >= MAX_FOREGROUND_TAIL_ITEMS {
            break;
        }
        if let Some(entry) = row.entry {
            tail_entries.push(entry);
        }
    }
    if !tail_entries.is_empty() {
        index.upsert_recent_tail(project_id, &tail_entries, MAX_FOREGROUND_TAIL_ITEMS)?;
    }
    Ok(false)
}
