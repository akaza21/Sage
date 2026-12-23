//! Normalized pull-request rows keyed by `(host, repo, number)` plus the
//! `chat_pull_request_links` that attach them to chats, so one refresh updates
//! every chat that links the same pull request. Replaces the per-chat
//! `chat_pull_requests` table; the one-time data move runs only after a
//! verified `VACUUM INTO` backup of `settings.db`.

mod migrate;

use rusqlite::{Connection, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

pub(super) use self::migrate::{backup_before_migrate, migrate};
use super::SettingsStore;

const MAX_LINKS_PER_CHAT: i64 = 64;
const MAX_PULL_REQUEST_ROWS: i64 = 2_048;
const MAX_LOADED_LINKS: i64 = 8_192;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PullRequestState {
    Open,
    Merged,
    Draft,
    Closed,
    /// The forge answered and the pull request does not exist (or is hidden).
    NotFound,
    /// Never fetched successfully; the UI says so instead of guessing.
    #[default]
    Unknown,
}

impl PullRequestState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Merged => "merged",
            Self::Draft => "draft",
            Self::Closed => "closed",
            Self::NotFound => "notFound",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim() {
            "open" => Self::Open,
            "merged" => Self::Merged,
            "draft" => Self::Draft,
            "closed" => Self::Closed,
            "notFound" => Self::NotFound,
            _ => Self::Unknown,
        }
    }

    /// Open and draft pull requests change often; the rest rarely.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Open | Self::Draft | Self::Unknown)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestChecks {
    pub passed: u32,
    pub failed: u32,
    pub running: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PullRequestReview {
    Approved,
    ChangesRequested,
    Required,
}

/// One pull request as the forge last reported it. `repo` is `owner/name`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestRecord {
    pub host: String,
    pub repo: String,
    pub number: u64,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub state: PullRequestState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at_ms: Option<i64>,
    /// Classified, secret-free reason the last refresh failed (≤256 B).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<PullRequestChecks>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<PullRequestReview>,
}

fn validate_chat_id(chat_id: &str) -> AppResult<&str> {
    let trimmed = chat_id.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
        return Err(AppError::InvalidRequest("invalid chat identifier".into()));
    }
    Ok(trimmed)
}

fn clip(raw: &str, max: usize) -> String {
    let clean: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control() || matches!(*c, ' ' | '\n'))
        .collect();
    let mut end = clean.len().min(max);
    while !clean.is_char_boundary(end) {
        end -= 1;
    }
    clean[..end].to_owned()
}

fn clip_opt(raw: Option<&str>, max: usize) -> Option<String> {
    raw.map(|value| clip(value, max)).filter(|v| !v.is_empty())
}

fn now_ms() -> i64 {
    sage_core::time::now_millis()
}

fn key_parts(record: &PullRequestRecord) -> Option<(String, String, i64)> {
    let host = clip(&record.host, 253).to_ascii_lowercase();
    let repo = clip(&record.repo, 201);
    let number = i64::try_from(record.number).ok().filter(|n| *n > 0)?;
    (!host.is_empty() && !repo.is_empty()).then_some((host, repo, number))
}

const RECORD_COLUMNS: &str = "p.host, p.repo, p.number, p.url, p.title, p.state, p.head_ref,
    p.base_ref, p.author, p.body_preview, p.merged_at_ms, p.closed_at_ms, p.updated_at_ms,
    p.last_error, p.fetched_at_ms";

fn record_from_row(row: &rusqlite::Row<'_>, offset: usize) -> rusqlite::Result<PullRequestRecord> {
    let state: String = row.get(offset + 5)?;
    Ok(PullRequestRecord {
        host: row.get(offset)?,
        repo: row.get(offset + 1)?,
        number: row.get::<_, i64>(offset + 2)?.max(0) as u64,
        url: row.get(offset + 3)?,
        title: row.get(offset + 4)?,
        state: PullRequestState::parse(&state),
        head_ref: row.get(offset + 6)?,
        base_ref: row.get(offset + 7)?,
        author: row.get(offset + 8)?,
        body_preview: row.get(offset + 9)?,
        merged_at_ms: row.get(offset + 10)?,
        closed_at_ms: row.get(offset + 11)?,
        updated_at_ms: row.get(offset + 12)?,
        last_error: row.get(offset + 13)?,
        fetched_at_ms: row.get(offset + 14)?,
        ..PullRequestRecord::default()
    })
}

impl SettingsStore {
    /// Every chat link with its pull request, newest link first, bounded.
    pub fn load_chat_pull_request_links(&self) -> AppResult<Vec<(String, PullRequestRecord)>> {
        let connection = self.lock();
        let mut stmt = connection
            .prepare(&format!(
                "SELECT l.chat_id, {RECORD_COLUMNS}
                 FROM chat_pull_request_links l
                 JOIN pull_requests p USING (host, repo, number)
                 ORDER BY l.linked_at_ms DESC, l.rowid DESC LIMIT ?1"
            ))
            .db()?;
        let rows = stmt
            .query_map([MAX_LOADED_LINKS], |row| {
                Ok((row.get::<_, String>(0)?, record_from_row(row, 1)?))
            })
            .db()?;
        rows.collect::<Result<Vec<_>, _>>().db()
    }

    /// The pull requests one chat links, newest link first.
    pub fn list_chat_pull_requests(&self, chat_id: &str) -> AppResult<Vec<PullRequestRecord>> {
        let chat_id = validate_chat_id(chat_id)?;
        let connection = self.lock();
        let mut stmt = connection
            .prepare(&format!(
                "SELECT {RECORD_COLUMNS}
                 FROM chat_pull_request_links l
                 JOIN pull_requests p USING (host, repo, number)
                 WHERE l.chat_id = ?1 ORDER BY l.linked_at_ms DESC, l.rowid DESC LIMIT ?2"
            ))
            .db()?;
        let rows = stmt
            .query_map(params![chat_id, MAX_LINKS_PER_CHAT], |row| {
                record_from_row(row, 0)
            })
            .db()?;
        rows.collect::<Result<Vec<_>, _>>().db()
    }

    /// Persists `chat_id`'s links in one transaction using strictly descending
    /// monotonic `linked_at_ms` stamps matching `ordered_newest_first` so
    /// restarts restore the exact live order without same-millisecond ties.
    pub fn sync_chat_pull_request_links(
        &self,
        chat_id: &str,
        ordered_newest_first: &[PullRequestRecord],
    ) -> AppResult<()> {
        let chat_id = validate_chat_id(chat_id)?;
        if ordered_newest_first.is_empty() {
            return Ok(());
        }
        let connection = self.lock();
        let tx = connection.unchecked_transaction().db()?;
        let current_max: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(linked_at_ms), 0) FROM chat_pull_request_links",
                [],
                |row| row.get(0),
            )
            .db()?;
        let base = now_ms().max(current_max);
        let total = ordered_newest_first.len() as i64;
        for (idx, record) in ordered_newest_first.iter().enumerate() {
            let Some((host, repo, number)) = key_parts(record) else {
                continue;
            };
            let url = clip(&record.url, 512);
            let stamp = base + (total - idx as i64);
            tx.execute(
                "INSERT OR IGNORE INTO pull_requests (host, repo, number, url, state)
                 VALUES (?1, ?2, ?3, ?4, 'unknown')",
                params![host, repo, number, url],
            )
            .db()?;
            tx.execute(
                "INSERT INTO chat_pull_request_links (chat_id, host, repo, number, linked_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(chat_id, host, repo, number) DO UPDATE SET linked_at_ms = excluded.linked_at_ms",
                params![chat_id, host, repo, number, stamp],
            )
            .db()?;
        }
        tx.execute(
            "DELETE FROM chat_pull_request_links WHERE chat_id = ?1 AND rowid IN (
               SELECT rowid FROM chat_pull_request_links WHERE chat_id = ?1
               ORDER BY linked_at_ms DESC, rowid DESC LIMIT -1 OFFSET ?2)",
            params![chat_id, MAX_LINKS_PER_CHAT],
        )
        .db()?;
        prune_pull_requests(&tx)?;
        tx.commit().db()
    }

    /// Stores a successful fetch. A success always replaces `state`, including a reopen.
    pub fn upsert_pull_request(&self, record: &PullRequestRecord) -> AppResult<()> {
        let Some((host, repo, number)) = key_parts(record) else {
            return Ok(());
        };
        let connection = self.lock();
        connection
            .execute(
                "INSERT INTO pull_requests (
                   host, repo, number, url, title, state, head_ref, base_ref, author, body_preview,
                   merged_at_ms, closed_at_ms, updated_at_ms, last_error, fetched_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, NULL, ?14)
                 ON CONFLICT(host, repo, number) DO UPDATE SET
                   url = excluded.url, title = excluded.title, state = excluded.state,
                   head_ref = excluded.head_ref, base_ref = excluded.base_ref,
                   author = excluded.author, body_preview = excluded.body_preview,
                   merged_at_ms = excluded.merged_at_ms, closed_at_ms = excluded.closed_at_ms,
                   updated_at_ms = excluded.updated_at_ms, last_error = NULL,
                   fetched_at_ms = excluded.fetched_at_ms",
                params![
                    host,
                    repo,
                    number,
                    clip(&record.url, 512),
                    clip_opt(record.title.as_deref(), 256),
                    record.state.as_str(),
                    clip_opt(record.head_ref.as_deref(), 128),
                    clip_opt(record.base_ref.as_deref(), 128),
                    clip_opt(record.author.as_deref(), 64),
                    clip_opt(record.body_preview.as_deref(), 512),
                    record.merged_at_ms,
                    record.closed_at_ms,
                    record.updated_at_ms,
                    record.fetched_at_ms.unwrap_or_else(now_ms),
                ],
            )
            .db()?;
        Ok(())
    }

    /// Stores a failed fetch's reason. A failure never overwrites `state`.
    pub fn record_pull_request_error(
        &self,
        record: &PullRequestRecord,
        error: &str,
    ) -> AppResult<()> {
        let Some((host, repo, number)) = key_parts(record) else {
            return Ok(());
        };
        self.lock()
            .execute(
                "UPDATE pull_requests SET last_error = ?4
                 WHERE host = ?1 AND repo = ?2 AND number = ?3",
                params![host, repo, number, clip(error, 256)],
            )
            .db()?;
        Ok(())
    }

    /// Removes links of chats no longer present (`BB22`) and pull requests no chat links.
    pub fn retain_overview_chats<F>(&self, mut keep: F) -> AppResult<()>
    where
        F: FnMut(&str) -> AppResult<bool>,
    {
        let connection = self.lock();
        let ids: Vec<String> = connection
            .prepare("SELECT DISTINCT chat_id FROM chat_pull_request_links")
            .db()?
            .query_map([], |row| row.get(0))
            .db()?
            .collect::<Result<Vec<_>, _>>()
            .db()?;
        for chat_id in ids {
            if !keep(&chat_id)? {
                connection
                    .execute(
                        "DELETE FROM chat_pull_request_links WHERE chat_id = ?1",
                        [&chat_id],
                    )
                    .db()?;
            }
        }
        prune_pull_requests(&connection)
    }
}

fn prune_pull_requests(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(&format!(
            "DELETE FROM pull_requests WHERE NOT EXISTS (
               SELECT 1 FROM chat_pull_request_links l
               WHERE l.host = pull_requests.host AND l.repo = pull_requests.repo
                 AND l.number = pull_requests.number);
             DELETE FROM pull_requests WHERE rowid IN (
               SELECT rowid FROM pull_requests
               ORDER BY COALESCE(fetched_at_ms, 0) DESC LIMIT -1 OFFSET {MAX_PULL_REQUEST_ROWS});"
        ))
        .db()?;
    Ok(())
}
