//! Keyset-paged active and archived thread summary queries (#1426).
//!
//! Wraps `sage-acp-store`'s indexed `thread_summaries` projection with
//! `AppResult` error mapping and page-scoped `archived_thread_chats` folding
//! so neither Bootstrap nor Archive needs to materialize full history.

use std::collections::HashSet;

use sage_acp_store::{
    BackfillStepOutcome, DEFAULT_SUMMARY_BACKFILL_BATCH, DEFAULT_SUMMARY_PAGE_SIZE,
    MAX_SUMMARY_PAGE_SIZE, StoreError, ThreadSummaryCursor, ThreadSummaryPage, ThreadSummaryQuery,
    ThreadSummaryRow, ThreadSummaryScope, ThreadSummarySort,
};
use sage_core::error::{AppError, AppResult};
use sage_db::database::Database;
use sage_domain::chat::ArchivedChatSummary;

use crate::settings_store::SettingsStore;

const MAX_ARCHIVED_FOLD_STEPS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedThreadSummaryItem {
    pub project_id: String,
    pub project_name: Option<String>,
    pub summary: ArchivedChatSummary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedThreadSummaryPage {
    pub items: Vec<ArchivedThreadSummaryItem>,
    pub next_cursor: Option<ThreadSummaryCursor>,
    pub total_roots: u64,
    pub store_revision: u64,
}

pub fn page_thread_summaries(
    database: &Database,
    query: &ThreadSummaryQuery,
) -> AppResult<ThreadSummaryPage> {
    sage_acp_store::page_thread_summaries(database, query).map_err(map_store_error)
}

pub fn count_thread_summaries(
    database: &Database,
    scope: ThreadSummaryScope,
    project_id: Option<&str>,
) -> AppResult<u64> {
    sage_acp_store::count_thread_summaries(database, scope, project_id).map_err(map_store_error)
}

pub fn backfill_thread_summaries_step(
    database: &Database,
    batch_size: usize,
) -> AppResult<BackfillStepOutcome> {
    sage_acp_store::backfill_thread_summaries_step(database, batch_size).map_err(map_store_error)
}

pub fn sync_dirty_thread_summaries(database: &Database, max_batch: usize) -> AppResult<usize> {
    sage_acp_store::sync_dirty_thread_summaries(database, max_batch).map_err(map_store_error)
}

/// Ensures `thread_summaries` is caught up before running one or more
/// `page_thread_summaries_in` reads under a shared read connection.
pub(crate) fn ensure_thread_summaries_synced(database: &Database) -> AppResult<()> {
    let _ = count_thread_summaries(database, ThreadSummaryScope::Active, None)?;
    Ok(())
}

/// Loads one keyset-paged slice of archived root threads, folding remembered
/// multi-chat archived families (`other_chats`) from `settings` strictly for
/// the returned page rather than scanning all archived history.
pub fn page_archived_threads(
    database: &Database,
    settings: &SettingsStore,
    project_id: Option<&str>,
    title_contains: Option<&str>,
    cursor: Option<ThreadSummaryCursor>,
    limit: usize,
) -> AppResult<ArchivedThreadSummaryPage> {
    let target = if limit == 0 {
        DEFAULT_SUMMARY_PAGE_SIZE
    } else {
        limit.min(MAX_SUMMARY_PAGE_SIZE)
    };
    let mut items = Vec::with_capacity(target);
    let mut seen_ids = HashSet::with_capacity(target);
    let mut next_cursor = cursor;
    let mut total_roots = 0u64;
    let mut store_revision = 0u64;

    for _ in 0..MAX_ARCHIVED_FOLD_STEPS {
        let remaining = target.saturating_sub(items.len());
        if remaining == 0 {
            break;
        }
        let page = page_thread_summaries(
            database,
            &ThreadSummaryQuery {
                scope: ThreadSummaryScope::Archived,
                project_id: project_id.map(str::to_owned),
                title_contains: title_contains.map(str::to_owned),
                sort: ThreadSummarySort::UpdatedAt,
                cursor: next_cursor.take(),
                limit: remaining,
            },
        )?;
        total_roots = page.total_roots;
        store_revision = page.store_revision;
        let step_cursor = page.next_cursor;
        if page.rows.is_empty() {
            next_cursor = None;
            break;
        }
        let row_ids: Vec<&str> = page.rows.iter().map(|r| r.chat_id.as_str()).collect();
        let parents = settings.archived_thread_parents_for(&row_ids)?;
        let candidate_roots: Vec<&str> = page
            .rows
            .iter()
            .filter(|r| !parents.contains_key(&r.chat_id))
            .map(|r| r.chat_id.as_str())
            .collect();
        let child_counts = settings.archived_thread_child_counts(&candidate_roots)?;

        for row in page.rows {
            if parents.contains_key(&row.chat_id) || !seen_ids.insert(row.chat_id.clone()) {
                continue;
            }
            let other_chats = child_counts.get(&row.chat_id).copied().unwrap_or(0);
            items.push(ArchivedThreadSummaryItem {
                project_id: row.project_id,
                project_name: row.project_name,
                summary: ArchivedChatSummary {
                    id: row.chat_id,
                    title: row.title,
                    other_chats,
                    updated_at: Some(row.updated_at),
                },
            });
        }
        next_cursor = step_cursor;
        if next_cursor.is_none() || items.len() >= target {
            break;
        }
    }

    Ok(ArchivedThreadSummaryPage {
        items,
        next_cursor,
        total_roots,
        store_revision,
    })
}

pub(crate) fn summary_row_to_archived(row: ThreadSummaryRow) -> ArchivedChatSummary {
    ArchivedChatSummary {
        id: row.chat_id,
        title: row.title,
        other_chats: 0,
        updated_at: Some(row.updated_at),
    }
}

pub(crate) fn map_store_error(error: StoreError) -> AppError {
    match error {
        StoreError::Capacity { resource, .. } => {
            AppError::ResourceLimit(format!("Storage limit reached ({resource})"))
        }
        other => AppError::InvalidRequest(other.to_string()),
    }
}

pub use sage_acp_store::{
    BackfillStepOutcome as ThreadSummaryBackfillOutcome,
    DEFAULT_SUMMARY_BACKFILL_BATCH as THREAD_SUMMARY_BACKFILL_BATCH,
    DEFAULT_SUMMARY_PAGE_SIZE as THREAD_SUMMARY_PAGE_SIZE,
    MAX_SUMMARY_PAGE_SIZE as MAX_THREAD_SUMMARY_PAGE_SIZE,
    ThreadSummaryCursor as PagedThreadCursor, ThreadSummaryPage as PagedThreadSummaries,
    ThreadSummaryQuery as PagedThreadQuery, ThreadSummaryRow as PagedThreadSummaryRow,
    ThreadSummaryScope as PagedThreadScope, ThreadSummarySort as PagedThreadSort,
};

const _: usize = DEFAULT_SUMMARY_BACKFILL_BATCH;
