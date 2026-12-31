use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, Transaction, params};
use sage_db::database::Database;
use serde_json::json;

use super::{StoreError, legacy_welcome, rows::Rows};

pub const DEFAULT_SUMMARY_BACKFILL_BATCH: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackfillStepOutcome {
    pub processed: usize,
    pub completed: bool,
    pub last_chat_id: String,
}

const EXPAND_FAMILY_SQL: &str = "WITH RECURSIVE
   seed(id) AS (
     SELECT DISTINCT value FROM json_each(?1) WHERE typeof(value) = 'text'
   ),
   related(id) AS (
     SELECT id FROM seed
   UNION
     SELECT l.parent_chat_id FROM related r
     JOIN chat_lineage l ON l.child_chat_id = r.id AND l.parent_project_id = l.child_project_id
   UNION
     SELECT l.child_chat_id FROM related r
     JOIN chat_lineage l ON l.parent_chat_id = r.id AND l.parent_project_id = l.child_project_id
   UNION
     SELECT d.parent_chat_id FROM related r
     JOIN delegated_subthreads d ON d.child_chat_id = r.id
   UNION
     SELECT d.child_chat_id FROM related r
     JOIN delegated_subthreads d ON d.parent_chat_id = r.id
   UNION
     SELECT m.id FROM related r
     JOIN workbench_tabs w ON w.id = r.id AND w.kind = 'chat'
     JOIN chats m ON m.id = json_extract(w.metadata_json, '$.parentChatId')
       AND m.project_id = w.project_id
   UNION
     SELECT w.id FROM related r
     JOIN chats p ON p.id = r.id
     JOIN workbench_tabs w ON w.project_id = p.project_id AND w.kind = 'chat'
       AND json_extract(w.metadata_json, '$.parentChatId') = p.id
   )
   SELECT id FROM related";

const COMPUTE_SUMMARY_SQL: &str = concat!(
    "WITH RECURSIVE
       requested(chat_id, excluded_turn) AS (
         SELECT json_extract(value, '$[0]'), COALESCE(json_extract(value, '$[1]'), '')
         FROM json_each(?1)
       ),
       open_chats(id, project_id, pinned) AS NOT MATERIALIZED (
         SELECT t.chat_id, t.project_id, w.pinned
         FROM chat_tabs t
         JOIN projects p ON p.id = t.project_id AND p.kind IN ('user', 'privateChat')
         JOIN workbench_tabs w ON w.id = t.tab_id
         WHERE COALESCE(json_extract(w.metadata_json, '$.ephemeral'), 0) = 0
           AND NOT EXISTS (SELECT 1 FROM delegated_subthreads d WHERE d.child_chat_id = t.chat_id)
       ),
       family(chat_id, ancestor_id, depth) AS (
         SELECT r.chat_id, r.chat_id, 0 FROM requested r
       UNION
         SELECT f.chat_id, l.parent_chat_id, f.depth + 1 FROM family f
         JOIN chat_lineage l ON l.child_chat_id = f.ancestor_id
           AND l.parent_project_id = l.child_project_id
         WHERE f.depth < 32
       UNION
         SELECT f.chat_id, d.parent_chat_id, f.depth + 1 FROM family f
         JOIN delegated_subthreads d ON d.child_chat_id = f.ancestor_id
         WHERE f.depth < 32
       UNION
         SELECT f.chat_id, m.id, f.depth + 1 FROM family f
         JOIN workbench_tabs w ON w.id = f.ancestor_id
         JOIN chats m ON m.id = json_extract(w.metadata_json, '$.parentChatId')
           AND m.project_id = w.project_id
         WHERE f.depth < 32
       )
     SELECT
       c.id,
       c.project_id,
       COALESCE((
         SELECT f.ancestor_id FROM family f
         JOIN open_chats a ON a.id = f.ancestor_id
         WHERE f.chat_id = c.id AND f.ancestor_id <> f.chat_id
         ORDER BY f.depth DESC, f.ancestor_id ASC LIMIT 1
       ), c.id) AS root_chat_id,
       CASE
         WHEN EXISTS(SELECT 1 FROM delegated_subthreads d WHERE d.child_chat_id = c.id) THEN 0
         WHEN EXISTS(SELECT 1 FROM open_chats o WHERE o.id = c.id) THEN
           CASE WHEN EXISTS(
             SELECT 1 FROM family f JOIN open_chats a ON a.id = f.ancestor_id
             WHERE f.chat_id = c.id AND f.ancestor_id <> f.chat_id
           ) THEN 0 ELSE 1 END
         ELSE 1
       END AS is_root,
       CASE WHEN EXISTS(SELECT 1 FROM chat_tabs ct WHERE ct.project_id = c.project_id AND ct.chat_id = c.id)
         THEN 0 ELSE 1
       END AS is_archived,
       COALESCE((
         SELECT w.pinned FROM chat_tabs ct
         JOIN workbench_tabs w ON w.id = ct.tab_id
         WHERE ct.project_id = c.project_id AND ct.chat_id = c.id
       ), 0) AS pinned,
       c.title,
       (SELECT s.binding_id FROM agent_sessions s
        WHERE s.project_id = c.project_id AND s.chat_id = c.id
        ORDER BY s.ordinal DESC, s.id DESC LIMIT 1) AS binding_id,
       c.created_at,
       c.updated_at,
       COALESCE(lt.terminal_at, lt.updated_at, c.updated_at) AS activity_at,
       lt.state,
       (SELECT tr.kind FROM acp_turn_terminal_reasons tr
        WHERE tr.session_id = lt.session_id
          AND tr.runtime_epoch = lt.runtime_epoch
          AND tr.turn_id = lt.id
        LIMIT 1) AS terminal_reason
     FROM requested r
     JOIN chats c ON c.id = r.chat_id
     JOIN projects p ON p.id = c.project_id AND p.kind IN ('user', 'privateChat')
     LEFT JOIN workbench_tabs wt ON wt.id = c.id
     LEFT JOIN turns lt ON lt.id = (
       SELECT latest.id FROM turns latest
       WHERE latest.session_id = (
         SELECT s.id FROM agent_sessions s
         WHERE s.project_id = c.project_id AND s.chat_id = c.id
           AND EXISTS (
             SELECT 1 FROM turns present
             WHERE present.session_id = s.id AND present.id <> r.excluded_turn AND ",
    crate::store::turn_undo::visible_turn!("present.session_id", "present.id"),
    "      )
         ORDER BY s.ordinal DESC, s.id DESC LIMIT 1
       )
       AND latest.id <> r.excluded_turn AND ",
    crate::store::turn_undo::visible_turn!("latest.session_id", "latest.id"),
    "  ORDER BY latest.ordinal DESC, latest.id DESC LIMIT 1
     )
     WHERE COALESCE(json_extract(wt.metadata_json, '$.ephemeral'), 0) = 0"
);

/// Advances the durable `thread_summaries` backfill by at most `batch_size`
/// chats inside one bounded transaction. Safe to interrupt and resume.
pub fn backfill_thread_summaries_step(
    database: &Database,
    batch_size: usize,
) -> Result<BackfillStepOutcome, StoreError> {
    let limit = batch_size.clamp(1, 512);
    let mut connection = database
        .write_connection()
        .map_err(|_| StoreError::Corrupt("storage recovery required"))?;
    let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let outcome = backfill_step_in(&tx, limit)?;
    tx.commit()?;
    Ok(outcome)
}

pub(super) fn backfill_step_in(
    tx: &Transaction<'_>,
    limit: usize,
) -> Result<BackfillStepOutcome, StoreError> {
    let (last_chat_id, completed): (String, bool) = tx.one(
        "SELECT last_chat_id, completed FROM thread_summary_backfill_state WHERE singleton = 1",
        [],
    )?;
    if completed {
        return Ok(BackfillStepOutcome {
            processed: 0,
            completed: true,
            last_chat_id,
        });
    }
    let chat_ids: Vec<String> = tx.cached_rows(
        "SELECT id FROM chats WHERE id > ?1 ORDER BY id ASC LIMIT ?2",
        params![last_chat_id, limit as i64],
    )?;
    let processed = chat_ids.len();
    if !chat_ids.is_empty() {
        let refs: Vec<&str> = chat_ids.iter().map(String::as_str).collect();
        recompute_summaries_for_chats_in(tx, &refs)?;
        delete_dirty_ids(tx, &refs)?;
    }
    let next_last = chat_ids.last().cloned().unwrap_or(last_chat_id);
    let done = processed < limit;
    tx.execute(
        "UPDATE thread_summary_backfill_state
         SET last_chat_id = ?1, completed = ?2
         WHERE singleton = 1",
        params![next_last, done],
    )?;
    Ok(BackfillStepOutcome {
        processed,
        completed: done,
        last_chat_id: next_last,
    })
}

/// Runs resumable bounded backfill steps until `thread_summaries` is caught up.
pub fn backfill_thread_summaries_to_completion(
    database: &Database,
    batch_size: usize,
) -> Result<usize, StoreError> {
    let mut total = 0_usize;
    loop {
        let step = backfill_thread_summaries_step(database, batch_size)?;
        total += step.processed;
        if step.completed {
            return Ok(total);
        }
    }
}

/// Flushes up to `max_batch` dirty chat IDs (and their connected thread
/// families) into `thread_summaries` inside the caller's transaction.
pub fn sync_dirty_thread_summaries_in(
    tx: &Transaction<'_>,
    max_batch: usize,
) -> Result<usize, StoreError> {
    let limit = max_batch.clamp(1, 512);
    let dirty: Vec<String> = tx.cached_rows(
        "SELECT chat_id FROM thread_summary_dirty ORDER BY chat_id ASC LIMIT ?1",
        [limit as i64],
    )?;
    if dirty.is_empty() {
        return Ok(0);
    }
    let expanded = expand_related_chats(tx, &dirty)?;
    let expanded_refs: Vec<&str> = expanded.iter().map(String::as_str).collect();
    recompute_summaries_for_chats_in(tx, &expanded_refs)?;
    let dirty_refs: Vec<&str> = dirty.iter().map(String::as_str).collect();
    delete_dirty_ids(tx, &dirty_refs)?;
    Ok(dirty.len())
}

/// Flushes up to `max_batch` dirty chat IDs in a bounded write transaction.
pub fn sync_dirty_thread_summaries(
    database: &Database,
    max_batch: usize,
) -> Result<usize, StoreError> {
    let mut connection = database
        .write_connection()
        .map_err(|_| StoreError::Corrupt("storage recovery required"))?;
    let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let flushed = sync_dirty_thread_summaries_in(&tx, max_batch)?;
    tx.commit()?;
    Ok(flushed)
}

pub(super) fn ensure_synced(database: &Database) -> Result<(), StoreError> {
    let (completed, has_dirty): (bool, bool) = {
        let conn = database.read_connection();
        conn.one(
            "SELECT (SELECT completed FROM thread_summary_backfill_state WHERE singleton = 1),
                    EXISTS(SELECT 1 FROM thread_summary_dirty)",
            [],
        )?
    };
    if !completed {
        backfill_thread_summaries_to_completion(database, DEFAULT_SUMMARY_BACKFILL_BATCH)?;
    }
    if has_dirty {
        while sync_dirty_thread_summaries(database, DEFAULT_SUMMARY_BACKFILL_BATCH)? > 0 {}
    }
    Ok(())
}

fn expand_related_chats(
    connection: &Connection,
    seeds: &[String],
) -> Result<Vec<String>, StoreError> {
    let json_seeds = json!(seeds).to_string();
    Ok(connection.cached_rows(EXPAND_FAMILY_SQL, [json_seeds])?)
}

fn delete_dirty_ids(tx: &Transaction<'_>, ids: &[&str]) -> Result<(), StoreError> {
    if ids.is_empty() {
        return Ok(());
    }
    let json_ids = json!(ids).to_string();
    tx.prepare_cached(
        "DELETE FROM thread_summary_dirty
         WHERE chat_id IN (SELECT value FROM json_each(?1))",
    )?
    .execute([json_ids])?;
    Ok(())
}

use super::rows::row;

row! {
    struct ComputedSummaryRow {
        chat_id: String,
        project_id: String,
        root_chat_id: String,
        is_root: bool,
        is_archived: bool,
        pinned: bool,
        title: String,
        binding_id: Option<String>,
        created_at: i64,
        updated_at: i64,
        activity_at: i64,
        latest_turn_state: Option<String>,
        latest_turn_terminal_reason: Option<String>,
    }
}

pub(super) fn recompute_summaries_for_chats_in(
    tx: &Transaction<'_>,
    chat_ids: &[&str],
) -> Result<(), StoreError> {
    if chat_ids.is_empty() {
        return Ok(());
    }
    let mut unique = Vec::with_capacity(chat_ids.len());
    let mut seen = HashSet::with_capacity(chat_ids.len());
    for &id in chat_ids {
        if seen.insert(id) {
            unique.push(id);
        }
    }
    let welcomes = legacy_welcome::turn_ids_in(tx, &unique)?;
    let req_tuples: Vec<(&str, &str)> = unique
        .iter()
        .map(|&id| (id, welcomes.get(id).map_or("", String::as_str)))
        .collect();
    let req_json = serde_json::to_string(&req_tuples)
        .map_err(|_| StoreError::Corrupt("summary sync request"))?;

    let rows: Vec<ComputedSummaryRow> = tx.cached_rows(COMPUTE_SUMMARY_SQL, [req_json])?;

    let mut present: HashSet<&str> = HashSet::with_capacity(rows.len());
    let mut child_counts: HashMap<&str, i64> = HashMap::new();
    for row in &rows {
        present.insert(row.chat_id.as_str());
        if !row.is_root && !row.is_archived {
            *child_counts.entry(row.root_chat_id.as_str()).or_insert(0) += 1;
        }
    }

    let missing: Vec<&str> = unique
        .iter()
        .copied()
        .filter(|id| !present.contains(id))
        .collect();
    if !missing.is_empty() {
        tx.prepare_cached(
            "DELETE FROM thread_summaries WHERE chat_id IN (SELECT value FROM json_each(?1))",
        )?
        .execute([json!(missing).to_string()])?;
    }

    let mut upsert = tx.prepare_cached(
        "INSERT INTO thread_summaries (
           chat_id, project_id, root_chat_id, is_root, is_archived, pinned, title,
           binding_id, created_at, updated_at, activity_at, latest_turn_state,
           latest_turn_terminal_reason, member_count, revision
         ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,1)
         ON CONFLICT(chat_id) DO UPDATE SET
           project_id = excluded.project_id,
           root_chat_id = excluded.root_chat_id,
           is_root = excluded.is_root,
           is_archived = excluded.is_archived,
           pinned = excluded.pinned,
           title = excluded.title,
           binding_id = excluded.binding_id,
           created_at = excluded.created_at,
           updated_at = excluded.updated_at,
           activity_at = excluded.activity_at,
           latest_turn_state = excluded.latest_turn_state,
           latest_turn_terminal_reason = excluded.latest_turn_terminal_reason,
           member_count = excluded.member_count,
           revision = thread_summaries.revision + 1",
    )?;
    for row in &rows {
        let members = if row.is_root && !row.is_archived {
            1 + child_counts.get(row.chat_id.as_str()).copied().unwrap_or(0)
        } else {
            1
        };
        upsert.execute(params![
            row.chat_id,
            row.project_id,
            row.root_chat_id,
            row.is_root,
            row.is_archived,
            row.pinned,
            row.title,
            row.binding_id,
            row.created_at,
            row.updated_at,
            row.activity_at,
            row.latest_turn_state,
            row.latest_turn_terminal_reason,
            members,
        ])?;
    }
    Ok(())
}
