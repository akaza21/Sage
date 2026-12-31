use std::collections::HashMap;

use rusqlite::{Connection, params};
use sage_acp_store::{
    ThreadSummaryQuery, ThreadSummaryScope, ThreadSummarySort, page_thread_summaries_in,
};
use sage_core::error::{AppError, AppResult, refuse};
use sage_db::query::Query;
use sage_domain::chat::ArchivedChatSummary;

use crate::thread_summaries::{map_store_error, summary_row_to_archived};

const MAX_CHAT_ID_BYTES: usize = 512;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ProjectChatCounts {
    pub active_chats: u64,
    pub archived_chats: u64,
}

impl ProjectChatCounts {
    pub(crate) fn total(self) -> u64 {
        self.active_chats.saturating_add(self.archived_chats)
    }
}

pub fn validate_chat_identifier(label: &str, value: &str) -> AppResult<()> {
    if value.is_empty() || value.len() > MAX_CHAT_ID_BYTES || value.chars().any(char::is_control) {
        return refuse(format!("{label} is not a valid bounded Chat identifier"));
    }
    Ok(())
}

pub(crate) fn archived_chats_page_in(
    connection: &Connection,
    project_id: &str,
    limit: usize,
) -> AppResult<Vec<ArchivedChatSummary>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let page = page_thread_summaries_in(
        connection,
        &ThreadSummaryQuery {
            scope: ThreadSummaryScope::Archived,
            project_id: Some(project_id.to_owned()),
            title_contains: None,
            sort: ThreadSummarySort::UpdatedAt,
            cursor: None,
            limit,
        },
    )
    .map_err(map_store_error)?;
    Ok(page.rows.into_iter().map(summary_row_to_archived).collect())
}

pub(crate) fn chat_counts_by_project_in(
    connection: &Connection,
) -> AppResult<HashMap<String, ProjectChatCounts>> {
    let rows = connection.rows(
        "SELECT c.project_id,
                SUM(CASE WHEN EXISTS(
                  SELECT 1 FROM chat_tabs t
                  WHERE t.project_id = c.project_id AND t.chat_id = c.id
                ) THEN 1 ELSE 0 END),
                SUM(CASE WHEN NOT EXISTS(
                  SELECT 1 FROM chat_tabs t
                  WHERE t.project_id = c.project_id AND t.chat_id = c.id
                ) THEN 1 ELSE 0 END)
         FROM chats c
         GROUP BY c.project_id",
        [],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                ProjectChatCounts {
                    active_chats: u64::try_from(row.get::<_, i64>(1)?.max(0)).unwrap_or(0),
                    archived_chats: u64::try_from(row.get::<_, i64>(2)?.max(0)).unwrap_or(0),
                },
            ))
        },
    )?;
    Ok(rows.into_iter().collect())
}

pub(crate) fn next_tab_position(connection: &Connection, project_id: &str) -> AppResult<i64> {
    connection.value(
        "SELECT COALESCE(MAX(position),-1)+1 FROM workbench_tabs WHERE project_id=?1",
        [project_id],
    )
}

pub(crate) fn first_chat_tab(
    connection: &Connection,
    project_id: &str,
) -> AppResult<Option<String>> {
    connection.maybe(
        "SELECT id FROM workbench_tabs WHERE project_id=?1 AND kind='chat'
         ORDER BY position, id LIMIT 1",
        [project_id],
        |row| row.get(0),
    )
}

pub(crate) fn show_chat_tab(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    now: i64,
) -> AppResult<usize> {
    connection.run(
        "UPDATE project_layouts SET active_tab_id=?2, updated_at=?3 WHERE project_id=?1",
        params![project_id, chat_id, now],
    )
}

pub(crate) fn chat_is_attached(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
) -> AppResult<bool> {
    connection.value(
        "SELECT EXISTS(SELECT 1 FROM chat_tabs WHERE project_id=?1 AND chat_id=?2)",
        [project_id, chat_id],
    )
}

pub(crate) fn chat_title(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    missing: &str,
) -> AppResult<String> {
    connection
        .maybe(
            "SELECT title FROM chats WHERE project_id=?1 AND id=?2",
            params![project_id, chat_id],
            |row| row.get(0),
        )?
        .ok_or_else(|| AppError::InvalidRequest(missing.into()))
}

pub(crate) fn attach_chat_tab_in(
    transaction: &rusqlite::Transaction<'_>,
    project_id: &str,
    chat_id: &str,
    attached_at: i64,
) -> AppResult<()> {
    transaction.run(
        "INSERT OR IGNORE INTO chat_tabs(project_id,chat_id,tab_id,attached_at)
         VALUES (?1,?2,?2,?3)",
        params![project_id, chat_id, attached_at],
    )?;
    let attached: bool = transaction.value(
        "SELECT EXISTS(
           SELECT 1 FROM chat_tabs
           WHERE project_id=?1 AND chat_id=?2 AND tab_id=?2
         )",
        params![project_id, chat_id],
    )?;
    if !attached {
        return refuse("Chat tab identity conflicts with another attachment");
    }
    Ok(())
}
