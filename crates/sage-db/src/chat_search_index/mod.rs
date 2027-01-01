mod catchup;
mod reader;
mod schema;

use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use rusqlite::{Connection, OpenFlags, params};
use sage_core::error::AppResult;
use sage_core::sync::lock;

use crate::error::SqliteResultExt;
use crate::query::Query;

use self::reader::LastPhrase;
use self::schema::{init_schema, upsert_entries_in_tx};

/// Maximum items reconciled synchronously on a foreground search tail pass.
pub const MAX_FOREGROUND_TAIL_ITEMS: usize = 64;
/// Maximum items processed in a single incremental catch-up batch.
pub const MAX_CATCHUP_BATCH_ITEMS: usize = 512;

#[derive(Debug, Clone)]
pub struct IndexedChatItem {
    pub item_id: String,
    pub project_id: String,
    pub chat_id: String,
    pub session_id: String,
    pub turn_id: String,
    pub created_at: i64,
    pub ordinal: i64,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatSearchHit {
    pub chat_id: String,
    pub session_id: String,
    pub turn_id: String,
    pub content: String,
}

/// Durable catch-up cursor for a project in `chat-search.db`, tracking both
/// `max_rowid` (creation frontier) and `(max_updated_at, max_edited_rowid)`
/// (equal-millisecond-safe edit frontier).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChatSearchWatermark {
    pub max_rowid: i64,
    pub max_updated_at: i64,
    pub max_edited_rowid: i64,
    pub complete: bool,
    pub indexed_epoch: u64,
}

/// One bounded batch fetched by an incremental catch-up producer.
#[derive(Debug, Clone)]
pub struct CatchUpBatch {
    pub entries: Vec<IndexedChatItem>,
    pub next_watermark: ChatSearchWatermark,
    pub has_more: bool,
}

/// Outcome of one bounded incremental catch-up step.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CatchUpProgress {
    pub indexed_items: usize,
    pub complete: bool,
    pub writes: u64,
}

/// Equal-millisecond-safe edit cursor predicate matching
/// `(updated_at > cursor.0) || (updated_at == cursor.0 && rowid > cursor.1)`.
pub fn equal_ms_cursor_includes(updated_at: i64, rowid: i64, cursor: (i64, i64)) -> bool {
    updated_at > cursor.0 || (updated_at == cursor.0 && rowid > cursor.1)
}

/// Monotonically advances an `(updated_at, rowid)` tuple cursor.
pub fn advance_equal_ms_cursor(current: (i64, i64), candidate: (i64, i64)) -> (i64, i64) {
    if candidate > current {
        candidate
    } else {
        current
    }
}

#[derive(Debug)]
pub struct ChatSearchIndex {
    connection: Mutex<Connection>,
    reader: Option<Mutex<Option<Connection>>>,
    last_phrase: Mutex<LastPhrase>,
    pub(super) synced_epochs: Mutex<HashMap<String, (u64, bool)>>,
    pub(super) write_count: AtomicU64,
    is_disk: bool,
}

impl ChatSearchIndex {
    pub fn open_for_database_path(database_path: &Path) -> AppResult<Self> {
        let is_disk = database_path != Path::new(":memory:");
        let (connection, reader) = if is_disk {
            let sidecar = database_path
                .parent()
                .expect("validated database path")
                .join("chat-search.db");
            let conn = Connection::open(&sidecar).db()?;
            conn.pragma_update(None, "journal_mode", "WAL").db()?;
            conn.pragma_update(None, "synchronous", "NORMAL").db()?;
            conn.pragma_update(None, "busy_timeout", 2_000).db()?;
            conn.pragma_update(None, "cache_size", -512).db()?;
            conn.pragma_update(None, "wal_autocheckpoint", 256).db()?;
            conn.pragma_update(None, "journal_size_limit", 8 * 1024 * 1024)
                .db()?;
            init_schema(&conn)?;
            let ro = Connection::open_with_flags(
                &sidecar,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .db()?;
            ro.pragma_update(None, "busy_timeout", 2_000).db()?;
            ro.pragma_update(None, "query_only", true).db()?;
            ro.pragma_update(None, "cache_size", -512).db()?;
            ro.set_prepared_statement_cache_capacity(32);
            (conn, Some(Mutex::new(Some(ro))))
        } else {
            let conn = Connection::open_in_memory().db()?;
            init_schema(&conn)?;
            (conn, None)
        };
        Ok(Self {
            connection: Mutex::new(connection),
            reader,
            last_phrase: Mutex::default(),
            synced_epochs: Mutex::default(),
            write_count: AtomicU64::new(0),
            is_disk,
        })
    }

    pub fn watermark(&self, project_id: &str) -> AppResult<(i64, i64)> {
        let state = self.watermark_state(project_id)?;
        Ok((state.max_rowid, state.max_updated_at))
    }

    pub fn watermark_state(&self, project_id: &str) -> AppResult<ChatSearchWatermark> {
        self.with_reader(|conn| {
            Ok(conn
                .maybe(
                    "SELECT max_rowid, max_updated_at, max_edited_rowid, complete, indexed_epoch
                     FROM chat_search_watermarks WHERE project_id = ?1",
                    [project_id],
                    |row| {
                        let epoch: i64 = row.get(4)?;
                        Ok(ChatSearchWatermark {
                            max_rowid: row.get(0)?,
                            max_updated_at: row.get(1)?,
                            max_edited_rowid: row.get(2)?,
                            complete: row.get::<_, i64>(3)? != 0,
                            indexed_epoch: u64::try_from(epoch.max(0)).unwrap_or(0),
                        })
                    },
                )?
                .unwrap_or_default())
        })
    }

    /// Returns `true` when `project_id` has been verified caught up through
    /// `items_change_epoch` within this process, avoiding sync writes on unchanged
    /// repeated queries without trusting a stale pre-restart persisted epoch (#1427).
    pub fn is_up_to_date(&self, project_id: &str, items_change_epoch: u64) -> AppResult<bool> {
        Ok(lock(&self.synced_epochs)
            .get(project_id)
            .is_some_and(|&(epoch, complete)| complete && epoch >= items_change_epoch))
    }

    /// Records in-process that `project_id` has been verified against `items`
    /// through `epoch` without performing a SQLite write when watermarks match (#1427).
    pub fn mark_synced_for_epoch(&self, project_id: &str, epoch: u64, complete: bool) {
        lock(&self.synced_epochs).insert(project_id.to_owned(), (epoch, complete));
    }

    pub fn mark_project_dirty(&self, project_id: &str) {
        lock(&self.synced_epochs).remove(project_id);
    }

    pub fn write_count(&self) -> u64 {
        self.write_count.load(Ordering::Relaxed)
    }

    pub fn upsert_batch(
        &self,
        project_id: &str,
        max_rowid: i64,
        max_updated_at: i64,
        entries: &[IndexedChatItem],
    ) -> AppResult<()> {
        catchup::upsert_catchup_batch(
            self,
            project_id,
            ChatSearchWatermark {
                max_rowid,
                max_updated_at,
                max_edited_rowid: 0,
                complete: true,
                indexed_epoch: 0,
            },
            entries,
        )
    }

    pub fn upsert_catchup_batch(
        &self,
        project_id: &str,
        cursor: ChatSearchWatermark,
        entries: &[IndexedChatItem],
    ) -> AppResult<()> {
        catchup::upsert_catchup_batch(self, project_id, cursor, entries)
    }

    /// Upserts freshly committed items in one transaction without advancing watermarks.
    pub fn upsert_items_batch(&self, entries: &[IndexedChatItem]) -> AppResult<()> {
        if entries.is_empty() {
            return Ok(());
        }
        let mut conn = self.lock();
        let tx = conn.transaction().db()?;
        upsert_entries_in_tx(&tx, entries)?;
        tx.commit().db()?;
        self.write_count.fetch_add(1, Ordering::Relaxed);
        self.forget_last_phrase();
        Ok(())
    }

    /// Reconciles at most `max_entries.min(MAX_FOREGROUND_TAIL_ITEMS)` recent items
    /// synchronously without advancing the catch-up watermark past unindexed backlog.
    pub fn upsert_recent_tail(
        &self,
        project_id: &str,
        entries: &[IndexedChatItem],
        max_entries: usize,
    ) -> AppResult<usize> {
        catchup::upsert_recent_tail(self, project_id, entries, max_entries)
    }

    /// Executes one bounded incremental catch-up step with zero writes when already current.
    pub fn run_incremental_catchup<F>(
        &self,
        project_id: &str,
        batch_limit: usize,
        target_epoch: u64,
        fetch_batch: F,
    ) -> AppResult<CatchUpProgress>
    where
        F: FnMut(ChatSearchWatermark, usize) -> AppResult<CatchUpBatch>,
    {
        catchup::run_incremental_catchup(self, project_id, batch_limit, target_epoch, fetch_batch)
    }

    pub fn upsert_item(&self, entry: &IndexedChatItem) -> AppResult<()> {
        self.upsert_items_batch(std::slice::from_ref(entry))
    }

    pub fn query(
        &self,
        project_id: &str,
        query: &str,
        limit: usize,
    ) -> AppResult<Vec<ChatSearchHit>> {
        self.query_cancellable(project_id, query, limit, None)
    }

    pub fn query_cancellable(
        &self,
        project_id: &str,
        query: &str,
        limit: usize,
        cancel: Option<&Arc<AtomicBool>>,
    ) -> AppResult<Vec<ChatSearchHit>> {
        reader::query_cancellable(self, project_id, query, limit, cancel)
    }

    pub fn delete_chat(&self, project_id: &str, chat_id: &str) -> AppResult<usize> {
        let conn = self.lock();
        let removed = conn.run(
            "DELETE FROM chat_search_items WHERE project_id = ?1 AND chat_id = ?2",
            params![project_id, chat_id],
        )?;
        self.write_count.fetch_add(1, Ordering::Relaxed);
        lock(&self.synced_epochs).remove(project_id);
        self.forget_last_phrase();
        Ok(removed)
    }

    pub fn move_chat(
        &self,
        source_project_id: &str,
        target_project_id: &str,
        chat_id: &str,
    ) -> AppResult<usize> {
        if source_project_id == target_project_id {
            return Ok(0);
        }
        let mut conn = self.lock();
        let tx = conn.transaction().db()?;
        let moved = tx.run(
            "UPDATE chat_search_items SET project_id = ?2 WHERE project_id = ?1 AND chat_id = ?3",
            params![source_project_id, target_project_id, chat_id],
        )?;
        tx.commit().db()?;
        self.write_count.fetch_add(1, Ordering::Relaxed);
        {
            let mut synced = lock(&self.synced_epochs);
            synced.remove(source_project_id);
            synced.remove(target_project_id);
        }
        if moved > 0 {
            self.forget_last_phrase();
        }
        Ok(moved)
    }

    pub fn checkpoint_and_close(&self) {
        let _ = self.checkpoint_and_close_checked();
    }

    /// Closes the dedicated WAL reader, truncates the WAL, and switches to DELETE mode.
    pub fn checkpoint_and_close_checked(&self) -> bool {
        if let Some(reader) = &self.reader {
            lock(reader).take();
        }
        if !self.is_disk {
            return true;
        }
        let conn = self.lock();
        let busy = conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|flag| flag != 0)
            .unwrap_or(true);
        let _ = conn.pragma_update(None, "journal_mode", "DELETE");
        !busy
    }

    pub(super) fn forget_last_phrase(&self) {
        *lock(&self.last_phrase) = LastPhrase::default();
    }

    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        lock(&self.connection)
    }

    pub(super) fn with_reader<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> AppResult<T>,
    ) -> AppResult<T> {
        if let Some(reader) = &self.reader {
            let mut guard = lock(reader);
            if let Some(conn) = guard.as_mut() {
                return f(conn);
            }
        }
        let mut guard = self.lock();
        f(&mut guard)
    }
}
