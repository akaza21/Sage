use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use rusqlite::{Connection, ErrorCode, params};
use sage_core::error::AppResult;
use sage_core::sync::lock;

use crate::error::SqliteResultExt;

use super::{ChatSearchHit, ChatSearchIndex};

const MAX_KEPT_ROWS: usize = 512;

#[derive(Debug, Default)]
pub(super) struct LastPhrase {
    pub phrase: String,
    pub newest_rows: HashMap<String, Vec<i64>>,
}

struct ResetProgress<'a>(&'a mut Connection);

impl Drop for ResetProgress<'_> {
    fn drop(&mut self) {
        let _ = self.0.progress_handler(0, None::<fn() -> bool>);
    }
}

fn is_cancelled(cancel: Option<&Arc<AtomicBool>>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::Acquire))
}

fn is_interrupt(err: &rusqlite::Error) -> bool {
    matches!(
        err,
        rusqlite::Error::SqliteFailure(sqlite, _) if sqlite.code == ErrorCode::OperationInterrupted
    )
}

pub(super) fn query_cancellable(
    index: &ChatSearchIndex,
    project_id: &str,
    query: &str,
    limit: usize,
    cancel: Option<&Arc<AtomicBool>>,
) -> AppResult<Vec<ChatSearchHit>> {
    if limit == 0 || is_cancelled(cancel) {
        return Ok(Vec::new());
    }
    let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
    index.with_reader(|conn| {
        if let Some(flag) = cancel {
            let flag = Arc::clone(flag);
            conn.progress_handler(256, Some(move || flag.load(Ordering::Acquire)))
                .db()?;
        }
        let guard = ResetProgress(conn);
        let result = if query.chars().count() >= 3 {
            query_fts(index, guard.0, project_id, query, limit_i64, cancel)
        } else {
            query_short(guard.0, project_id, query, limit_i64, cancel)
        };
        match result {
            Ok(hits) => Ok(hits),
            Err(err) if is_interrupt(&err) && is_cancelled(cancel) => Ok(Vec::new()),
            Err(err) => Err(err).db(),
        }
    })
}

fn query_fts(
    index: &ChatSearchIndex,
    conn: &Connection,
    project_id: &str,
    query: &str,
    limit_i64: i64,
    cancel: Option<&Arc<AtomicBool>>,
) -> rusqlite::Result<Vec<ChatSearchHit>> {
    let rows = newest_rows(index, conn, project_id, fts5_literal_phrase(query), cancel)?;
    if rows.is_empty() || is_cancelled(cancel) {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare_cached(
        "SELECT chat_id, session_id, turn_id, content
         FROM chat_search_items
         WHERE rowid IN (SELECT value FROM json_each(?1))
         ORDER BY created_at DESC, ordinal DESC, item_id ASC
         LIMIT ?2",
    )?;
    let mapped = stmt.query_map(params![format!("{rows:?}"), limit_i64], |row| {
        Ok(ChatSearchHit {
            chat_id: row.get(0)?,
            session_id: row.get(1)?,
            turn_id: row.get(2)?,
            content: row.get(3)?,
        })
    })?;
    let mut out = Vec::new();
    for hit in mapped {
        if is_cancelled(cancel) {
            return Ok(Vec::new());
        }
        out.push(hit?);
    }
    Ok(out)
}

fn query_short(
    conn: &Connection,
    project_id: &str,
    query: &str,
    limit_i64: i64,
    cancel: Option<&Arc<AtomicBool>>,
) -> rusqlite::Result<Vec<ChatSearchHit>> {
    let mut stmt = conn.prepare_cached(
        "SELECT chat_id, session_id, turn_id, content
         FROM chat_search_items
         WHERE project_id = ?1 AND instr(lower(content), lower(?2)) > 0
         ORDER BY created_at DESC, ordinal DESC, item_id ASC
         LIMIT ?3",
    )?;
    let mapped = stmt.query_map(params![project_id, query, limit_i64], |row| {
        Ok(ChatSearchHit {
            chat_id: row.get(0)?,
            session_id: row.get(1)?,
            turn_id: row.get(2)?,
            content: row.get(3)?,
        })
    })?;
    let mut out = Vec::new();
    for hit in mapped {
        if is_cancelled(cancel) {
            return Ok(Vec::new());
        }
        out.push(hit?);
    }
    Ok(out)
}

fn newest_rows(
    index: &ChatSearchIndex,
    conn: &Connection,
    project_id: &str,
    phrase: String,
    cancel: Option<&Arc<AtomicBool>>,
) -> rusqlite::Result<Vec<i64>> {
    let mut last = lock(&index.last_phrase);
    if last.phrase != phrase {
        let mut newest_rows: HashMap<String, Vec<i64>> = HashMap::new();
        let mut stmt = conn.prepare_cached(
            "SELECT f.rowid, i.project_id
             FROM chat_search_fts f
             JOIN chat_search_items i ON i.rowid = f.rowid
             WHERE chat_search_fts MATCH ?1
             ORDER BY f.rowid DESC",
        )?;
        let mut found = stmt.query([&phrase])?;
        while let Some(row) = found.next()? {
            if is_cancelled(cancel) {
                return Ok(Vec::new());
            }
            let project = row.get_ref(1)?.as_str()?;
            if !newest_rows.contains_key(project) {
                newest_rows.insert(project.to_owned(), Vec::new());
            }
            if let Some(rows) = newest_rows.get_mut(project)
                && rows.len() < MAX_KEPT_ROWS
            {
                rows.push(row.get(0)?);
            }
        }
        *last = LastPhrase {
            phrase,
            newest_rows,
        };
    }
    Ok(last
        .newest_rows
        .get(project_id)
        .cloned()
        .unwrap_or_default())
}

fn fts5_literal_phrase(query: &str) -> String {
    let mut phrase = String::with_capacity(query.len() + 2);
    phrase.push('"');
    for ch in query.chars() {
        if ch == '"' {
            phrase.push('"');
        }
        phrase.push(ch);
    }
    phrase.push('"');
    phrase
}
