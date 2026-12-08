use rusqlite::{Connection, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

const MAX_PRS_PER_CHAT: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PullRequestState {
    Open,
    Merged,
    Draft,
    Closed,
    Unknown,
}

impl PullRequestState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Merged => "merged",
            Self::Draft => "draft",
            Self::Closed => "closed",
            Self::Unknown => "unknown",
        }
    }

    fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "open" => Self::Open,
            "merged" => Self::Merged,
            "draft" => Self::Draft,
            "closed" => Self::Closed,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatPullRequest {
    pub number: u64,
    pub repo: String,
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
    pub fetched_at_ms: Option<i64>,
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS chat_pull_requests (
               chat_id TEXT NOT NULL,
               repo TEXT NOT NULL,
               number INTEGER NOT NULL,
               url TEXT NOT NULL,
               title TEXT,
               state TEXT NOT NULL,
               head_ref TEXT,
               base_ref TEXT,
               author TEXT,
               body_preview TEXT,
               fetched_at_ms INTEGER,
               updated_at_ms INTEGER NOT NULL,
               PRIMARY KEY (chat_id, repo, number)
             ) STRICT;
             CREATE INDEX IF NOT EXISTS idx_chat_pull_requests_order
               ON chat_pull_requests(chat_id, updated_at_ms DESC);",
        )
        .db()?;
    Ok(())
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
    if clean.len() <= max {
        return clean;
    }
    let mut end = max;
    while end > 0 && !clean.is_char_boundary(end) {
        end -= 1;
    }
    clean[..end].to_owned()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl SettingsStore {
    pub fn list_chat_pull_requests(&self, chat_id: &str) -> AppResult<Vec<ChatPullRequest>> {
        let chat_id = validate_chat_id(chat_id)?;
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut stmt = connection
            .prepare(
                "SELECT number, repo, url, title, state, head_ref, base_ref, author, body_preview, fetched_at_ms
                 FROM chat_pull_requests
                 WHERE chat_id = ?1
                 ORDER BY updated_at_ms DESC
                 LIMIT ?2",
            )
            .db()?;
        let rows = stmt
            .query_map(params![chat_id, MAX_PRS_PER_CHAT as i64], |row| {
                let state: String = row.get(4)?;
                Ok(ChatPullRequest {
                    number: row.get::<_, i64>(0)?.max(0) as u64,
                    repo: row.get(1)?,
                    url: row.get(2)?,
                    title: row.get(3)?,
                    state: PullRequestState::parse(&state),
                    head_ref: row.get(5)?,
                    base_ref: row.get(6)?,
                    author: row.get(7)?,
                    body_preview: row.get(8)?,
                    fetched_at_ms: row.get(9)?,
                })
            })
            .db()?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.db()?);
        }
        Ok(out)
    }

    pub fn upsert_chat_pull_request(&self, chat_id: &str, pr: &ChatPullRequest) -> AppResult<()> {
        let chat_id = validate_chat_id(chat_id)?;
        let repo = clip(&pr.repo, 128);
        let url = clip(&pr.url, 512);
        if repo.is_empty() || url.is_empty() || pr.number == 0 {
            return Ok(());
        }
        let title = pr
            .title
            .as_deref()
            .map(|v| clip(v, 256))
            .filter(|v| !v.is_empty());
        let head_ref = pr
            .head_ref
            .as_deref()
            .map(|v| clip(v, 128))
            .filter(|v| !v.is_empty());
        let base_ref = pr
            .base_ref
            .as_deref()
            .map(|v| clip(v, 128))
            .filter(|v| !v.is_empty());
        let author = pr
            .author
            .as_deref()
            .map(|v| clip(v, 64))
            .filter(|v| !v.is_empty());
        let body_preview = pr
            .body_preview
            .as_deref()
            .map(|v| clip(v, 512))
            .filter(|v| !v.is_empty());
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO chat_pull_requests (
                   chat_id, repo, number, url, title, state, head_ref, base_ref, author,
                   body_preview, fetched_at_ms, updated_at_ms
                 )
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT(chat_id, repo, number) DO UPDATE SET
                   url = excluded.url,
                   title = COALESCE(excluded.title, chat_pull_requests.title),
                   state = CASE
                     WHEN excluded.state != 'unknown' THEN excluded.state
                     ELSE chat_pull_requests.state
                   END,
                   head_ref = COALESCE(excluded.head_ref, chat_pull_requests.head_ref),
                   base_ref = COALESCE(excluded.base_ref, chat_pull_requests.base_ref),
                   author = COALESCE(excluded.author, chat_pull_requests.author),
                   body_preview = COALESCE(excluded.body_preview, chat_pull_requests.body_preview),
                   fetched_at_ms = COALESCE(excluded.fetched_at_ms, chat_pull_requests.fetched_at_ms),
                   updated_at_ms = excluded.updated_at_ms",
                params![
                    chat_id,
                    repo,
                    pr.number as i64,
                    url,
                    title,
                    pr.state.as_str(),
                    head_ref,
                    base_ref,
                    author,
                    body_preview,
                    pr.fetched_at_ms,
                    now_ms(),
                ],
            )
            .db()?;
        connection
            .execute(
                "DELETE FROM chat_pull_requests
                 WHERE chat_id = ?1 AND (repo, number) IN (
                   SELECT repo, number FROM chat_pull_requests
                   WHERE chat_id = ?1
                   ORDER BY updated_at_ms DESC
                   LIMIT -1 OFFSET ?2
                 )",
                params![chat_id, MAX_PRS_PER_CHAT as i64],
            )
            .db()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_pull_requests_round_trip_and_cap_at_64() {
        let store = SettingsStore::in_memory().unwrap();
        for n in 1..=70_u64 {
            store
                .upsert_chat_pull_request(
                    "chat-pr",
                    &ChatPullRequest {
                        number: n,
                        repo: "org/sage".into(),
                        url: format!("https://github.com/org/sage/pull/{n}"),
                        title: Some(format!("PR #{n}")),
                        state: if n % 2 == 0 {
                            PullRequestState::Merged
                        } else {
                            PullRequestState::Open
                        },
                        head_ref: Some(format!("feat/{n}")),
                        base_ref: Some("main".into()),
                        author: Some("pragyash".into()),
                        body_preview: Some("Summary line".into()),
                        fetched_at_ms: Some(1_000 + n as i64),
                    },
                )
                .unwrap();
        }
        let rows = store.list_chat_pull_requests("chat-pr").unwrap();
        assert_eq!(rows.len(), MAX_PRS_PER_CHAT);
    }
}
