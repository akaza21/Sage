use rusqlite::{Connection, params};
use sage_db::database::Database;

use super::{
    StoreError,
    rows::{Rows, row},
    thread_summary_sync,
    threads::ListedThread,
};

pub const DEFAULT_SUMMARY_PAGE_SIZE: usize = 50;
pub const MAX_SUMMARY_PAGE_SIZE: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadSummaryScope {
    Active,
    Archived,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadSummarySort {
    UpdatedAt,
    ActivityAt,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSummaryCursor {
    pub sort_at: i64,
    pub chat_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadSummaryQuery {
    pub scope: ThreadSummaryScope,
    pub project_id: Option<String>,
    pub title_contains: Option<String>,
    pub sort: ThreadSummarySort,
    pub cursor: Option<ThreadSummaryCursor>,
    pub limit: usize,
}

impl Default for ThreadSummaryQuery {
    fn default() -> Self {
        Self {
            scope: ThreadSummaryScope::Active,
            project_id: None,
            title_contains: None,
            sort: ThreadSummarySort::UpdatedAt,
            cursor: None,
            limit: DEFAULT_SUMMARY_PAGE_SIZE,
        }
    }
}

row! {
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct ThreadSummaryRow {
        pub project_id: String,
        pub project_name: Option<String>,
        pub chat_id: String,
        pub root_chat_id: String,
        pub is_archived: bool,
        pub pinned: bool,
        pub title: String,
        pub binding_id: Option<String>,
        pub created_at: i64,
        pub updated_at: i64,
        pub activity_at: i64,
        pub latest_turn_state: Option<String>,
        pub latest_turn_terminal_reason: Option<String>,
        pub member_count: i64,
        pub revision: i64,
    }
}

impl ThreadSummaryRow {
    pub fn to_listed_thread(&self) -> ListedThread {
        ListedThread {
            project_id: self.project_id.clone(),
            project_name: self.project_name.clone(),
            thread_id: self.chat_id.clone(),
            title: self.title.clone(),
            updated_at: self.updated_at,
            pinned: self.pinned,
            binding_id: self.binding_id.clone(),
            created_at: self.created_at,
            parent_chat_id: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadSummaryPage {
    pub rows: Vec<ThreadSummaryRow>,
    pub next_cursor: Option<ThreadSummaryCursor>,
    pub total_roots: u64,
    pub store_revision: u64,
}

const SELECT_COLUMNS: &str = "ts.project_id, IIF(p.kind = 'user', p.name, NULL), ts.chat_id,
    ts.root_chat_id, ts.is_archived, ts.pinned, ts.title, ts.binding_id,
    ts.created_at, ts.updated_at, ts.activity_at, ts.latest_turn_state,
    ts.latest_turn_terminal_reason, ts.member_count, ts.revision";

/// Fetches one keyset-paged slice of active or archived root thread summaries
/// from `thread_summaries` on `database.read_connection()` without touching
/// `items` or loading full history (#1426).
pub fn page_thread_summaries(
    database: &Database,
    query: &ThreadSummaryQuery,
) -> Result<ThreadSummaryPage, StoreError> {
    thread_summary_sync::ensure_synced(database)?;
    let connection = database.read_connection();
    page_thread_summaries_in(&connection, query)
}

/// Counts active or archived root threads from the covering `thread_summaries`
/// index without loading rows.
pub fn count_thread_summaries(
    database: &Database,
    scope: ThreadSummaryScope,
    project_id: Option<&str>,
) -> Result<u64, StoreError> {
    thread_summary_sync::ensure_synced(database)?;
    let connection = database.read_connection();
    count_roots_in(&connection, scope, project_id)
}

pub fn page_thread_summaries_in(
    connection: &Connection,
    query: &ThreadSummaryQuery,
) -> Result<ThreadSummaryPage, StoreError> {
    let limit = if query.limit == 0 {
        DEFAULT_SUMMARY_PAGE_SIZE
    } else {
        query.limit.min(MAX_SUMMARY_PAGE_SIZE)
    };
    let is_archived = matches!(query.scope, ThreadSummaryScope::Archived);
    let sort_col = match query.sort {
        ThreadSummarySort::UpdatedAt => "ts.updated_at",
        ThreadSummarySort::ActivityAt => "ts.activity_at",
    };
    let project_clause = if query.project_id.is_some() {
        "AND ts.project_id = ?2 "
    } else {
        ""
    };
    let title_filter = query
        .title_contains
        .as_deref()
        .map(str::trim)
        .filter(|needle| !needle.is_empty());
    let title_clause = if title_filter.is_some() {
        "AND instr(lower(ts.title), lower(?5)) > 0 "
    } else {
        ""
    };
    let cursor_clause = if query.cursor.is_some() {
        format!("AND {sort_col} <= ?3 AND ({sort_col} < ?3 OR ts.chat_id > ?4) ")
    } else {
        String::new()
    };
    let sql = format!(
        "SELECT {SELECT_COLUMNS}
         FROM thread_summaries ts
         JOIN projects p ON p.id = ts.project_id
         WHERE ts.is_archived = ?1 AND ts.is_root = 1
           {project_clause}{cursor_clause}{title_clause}
         ORDER BY {sort_col} DESC, ts.chat_id ASC
         LIMIT ?6"
    );
    let cursor_at = query.cursor.as_ref().map(|c| c.sort_at);
    let cursor_id = query.cursor.as_ref().map(|c| c.chat_id.as_str());
    let mut rows: Vec<ThreadSummaryRow> = connection.cached_rows(
        &sql,
        params![
            is_archived,
            query.project_id.as_deref(),
            cursor_at,
            cursor_id,
            title_filter,
            (limit + 1) as i64,
        ],
    )?;
    let has_more = rows.len() > limit;
    if has_more {
        rows.truncate(limit);
    }
    let next_cursor = if has_more {
        rows.last().map(|row| ThreadSummaryCursor {
            sort_at: match query.sort {
                ThreadSummarySort::UpdatedAt => row.updated_at,
                ThreadSummarySort::ActivityAt => row.activity_at,
            },
            chat_id: row.chat_id.clone(),
        })
    } else {
        None
    };
    let total_roots = count_roots_in(connection, query.scope, query.project_id.as_deref())?;
    let store_revision: i64 = connection.one(
        "SELECT revision FROM acp_store_usage WHERE singleton = 1",
        [],
    )?;
    Ok(ThreadSummaryPage {
        rows,
        next_cursor,
        total_roots,
        store_revision: u64::try_from(store_revision).unwrap_or(0),
    })
}

fn count_roots_in(
    connection: &Connection,
    scope: ThreadSummaryScope,
    project_id: Option<&str>,
) -> Result<u64, StoreError> {
    let sql = match (scope, project_id.is_some()) {
        (ThreadSummaryScope::Active, true) => {
            "SELECT COALESCE(active_roots, 0) FROM thread_summary_counts WHERE project_id = ?1"
        }
        (ThreadSummaryScope::Archived, true) => {
            "SELECT COALESCE(archived_roots, 0) FROM thread_summary_counts WHERE project_id = ?1"
        }
        (ThreadSummaryScope::Active, false) => {
            "SELECT COALESCE(SUM(active_roots), 0) FROM thread_summary_counts"
        }
        (ThreadSummaryScope::Archived, false) => {
            "SELECT COALESCE(SUM(archived_roots), 0) FROM thread_summary_counts"
        }
    };
    let count: i64 = match project_id {
        Some(project_id) => connection.maybe(sql, [project_id])?.unwrap_or(0),
        None => connection.one(sql, [])?,
    };
    Ok(u64::try_from(count).unwrap_or(0))
}
