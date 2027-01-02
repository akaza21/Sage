pub const READER_BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(250);

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use rusqlite::{Connection, Row};
use sage_core::error::{AppError, AppResult, refuse};
use sage_db::{
    chat_search_index::{CatchUpProgress, MAX_CATCHUP_BATCH_ITEMS},
    database::Database,
    error::SqliteResultExt,
};
use serde::{Deserialize, Serialize};

use sage_acp_protocol::intent::NormalizedPayload;
use sage_acp_store::decode_payload;

pub(crate) const MAX_CHAT_SEARCH_QUERY_BYTES: usize = 256;
pub(crate) const MAX_CHAT_SEARCH_RESULTS: usize = 64;
pub(crate) const MAX_CHAT_SEARCH_SNIPPET_BYTES: usize = 2 * 1024;
pub(crate) const MAX_CHAT_SEARCH_RESPONSE_BYTES: usize = 64 * 1024;
const MAX_CHAT_SEARCH_DURATION: Duration = Duration::from_millis(250);
const MAX_SAFE_JAVASCRIPT_INTEGER: u64 = 9_007_199_254_740_991;

mod catchup;
mod fts;
mod reader;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectChatSearchRequest {
    pub project_id: String,
    pub project_generation: u64,
    pub expected_transition_epoch: u64,
    pub query: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectChatSearchResult {
    pub chat_id: String,
    pub title: String,
    pub attached: bool,
    pub matched_title: bool,
    pub snippet: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SearchedTexts {
    #[default]
    All,
    Indexing,
    Failed,
    OutOfTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectChatSearchResponse {
    pub project_id: String,
    pub project_generation: u64,
    pub transition_epoch: u64,
    pub query: String,
    pub results: Vec<ProjectChatSearchResult>,
    pub has_more: bool,
    pub searched: SearchedTexts,
    pub elapsed_ms: u64,
}

struct FoundChat {
    chat: ProjectChatSearchResult,
    ordinal: i64,
}

const CHATS: &str = "SELECT c.id,c.title,EXISTS(
       SELECT 1 FROM chat_tabs a WHERE a.project_id=c.project_id AND a.chat_id=c.id
     ),c.updated_at,c.ordinal
     FROM chats c
     WHERE c.project_id=?1
       AND c.id NOT IN (SELECT id FROM workbench_tabs
       WHERE json_extract(metadata_json,'$.ephemeral')=1)";

impl FoundChat {
    fn read(row: &Row<'_>, needle: &str) -> rusqlite::Result<Self> {
        let title: String = row.get(1)?;
        Ok(Self {
            chat: ProjectChatSearchResult {
                chat_id: row.get(0)?,
                matched_title: title.to_lowercase().contains(needle),
                title,
                attached: row.get(2)?,
                snippet: None,
                updated_at: row.get(3)?,
            },
            ordinal: row.get(4)?,
        })
    }
}

#[derive(Clone, Copy)]
struct Deadline<'a> {
    until: Instant,
    cancel: Option<&'a Arc<AtomicBool>>,
}

impl Deadline<'_> {
    fn check(self) -> AppResult<()> {
        if self.cancel.is_some_and(|flag| flag.load(Ordering::Acquire))
            || Instant::now() >= self.until
        {
            return Err(Self::exceeded());
        }
        Ok(())
    }

    fn read<T>(self, result: rusqlite::Result<T>) -> AppResult<T> {
        match result {
            Err(rusqlite::Error::SqliteFailure(error, _))
                if error.code == rusqlite::ErrorCode::OperationInterrupted =>
            {
                Err(Self::exceeded())
            }
            other => {
                self.check()?;
                other.db()
            }
        }
    }

    fn exceeded() -> AppError {
        AppError::ResourceLimit("Chat search deadline was exceeded".into())
    }
}

pub fn validate_chat_search_request(request: &ProjectChatSearchRequest) -> AppResult<String> {
    if request.project_id.is_empty()
        || request.project_id.len() > 512
        || request.project_id.chars().any(char::is_control)
    {
        return refuse("Chat search requires a valid Project identifier");
    }
    if request.project_generation > MAX_SAFE_JAVASCRIPT_INTEGER
        || request.expected_transition_epoch > MAX_SAFE_JAVASCRIPT_INTEGER
    {
        return refuse("Chat search intent generation is invalid");
    }
    let query = request.query.trim();
    if query.len() > MAX_CHAT_SEARCH_QUERY_BYTES {
        return Err(AppError::ResourceLimit(format!(
            "Chat search query exceeds the {MAX_CHAT_SEARCH_QUERY_BYTES}-byte limit"
        )));
    }
    if query.chars().any(char::is_control) {
        return refuse("Chat search query must not contain control characters");
    }
    Ok(query.into())
}

pub fn search_project_chats(
    database: &Database,
    request: &ProjectChatSearchRequest,
) -> AppResult<ProjectChatSearchResponse> {
    search_project_chats_cancellable(database, request, None)
}

/// Searches chat titles and full-text messages with cooperative cancellation,
/// bounded foreground tail reconciliation, and explicit `SearchedTexts::Indexing`
/// status when background catch-up still has backlog remaining (#1427).
pub fn search_project_chats_cancellable(
    database: &Database,
    request: &ProjectChatSearchRequest,
    cancel: Option<&Arc<AtomicBool>>,
) -> AppResult<ProjectChatSearchResponse> {
    let query = validate_chat_search_request(request)?;
    reader::with_snapshot(
        database,
        MAX_CHAT_SEARCH_DURATION,
        cancel,
        |connection, started| {
            let deadline = Deadline {
                until: started + MAX_CHAT_SEARCH_DURATION,
                cancel,
            };
            let mut searched = SearchedTexts::All;
            let mut found = title_matches(connection, &request.project_id, &query.to_lowercase())?;
            if !query.is_empty() {
                match fts::add_text_matches(
                    database,
                    connection,
                    &request.project_id,
                    &query,
                    &mut found,
                    deadline,
                ) {
                    Ok(status) => searched = status,
                    Err(error) => {
                        tracing::warn!(%error, "chat texts could not be searched");
                        searched = match deadline.check() {
                            Ok(()) => SearchedTexts::Failed,
                            Err(_) => SearchedTexts::OutOfTime,
                        };
                    }
                }
                found.sort_by(|left, right| {
                    (right.chat.updated_at, right.ordinal)
                        .cmp(&(left.chat.updated_at, left.ordinal))
                        .then_with(|| left.chat.chat_id.cmp(&right.chat.chat_id))
                });
            }

            let mut response = ProjectChatSearchResponse {
                project_id: request.project_id.clone(),
                project_generation: request.project_generation,
                transition_epoch: request.expected_transition_epoch,
                query,
                results: Vec::new(),
                has_more: true,
                searched: SearchedTexts::OutOfTime,
                elapsed_ms: u64::MAX,
            };
            let mut bytes = encoded_bytes(&response)?;
            response.has_more = false;
            response.searched = searched;
            for FoundChat { chat, .. } in found {
                let more = encoded_bytes(&chat)? + usize::from(!response.results.is_empty());
                if response.results.len() == MAX_CHAT_SEARCH_RESULTS
                    || bytes + more > MAX_CHAT_SEARCH_RESPONSE_BYTES
                {
                    response.has_more = true;
                    continue;
                }
                bytes += more;
                response.results.push(chat);
            }
            response.elapsed_ms = started.elapsed().as_millis().try_into().unwrap_or(u64::MAX);
            Ok(response)
        },
    )
}

/// Runs one bounded incremental FTS catch-up step for `project_id` (#1427).
pub fn catchup_project_chat_search(
    database: &Database,
    project_id: &str,
    batch_limit: usize,
) -> AppResult<CatchUpProgress> {
    crate::chat_rows::validate_chat_identifier("Project ID", project_id)?;
    let limit = if batch_limit == 0 {
        MAX_CATCHUP_BATCH_ITEMS
    } else {
        batch_limit
    };
    catchup::catchup_project_step(database, project_id, limit)
}

/// Runs bounded incremental FTS catch-up batches until `project_id` converges
/// or `cancel` is signalled (#1427).
pub fn catchup_project_chat_search_to_completion(
    database: &Database,
    project_id: &str,
    batch_limit: usize,
    cancel: Option<&Arc<AtomicBool>>,
) -> AppResult<CatchUpProgress> {
    crate::chat_rows::validate_chat_identifier("Project ID", project_id)?;
    let limit = if batch_limit == 0 {
        MAX_CATCHUP_BATCH_ITEMS
    } else {
        batch_limit
    };
    catchup::catchup_project_to_completion(database, project_id, limit, cancel)
}

fn title_matches(
    connection: &Connection,
    project_id: &str,
    needle: &str,
) -> AppResult<Vec<FoundChat>> {
    connection
        .prepare(&format!(
            "{CHATS} ORDER BY c.updated_at DESC,c.ordinal DESC,c.id ASC"
        ))
        .and_then(|mut statement| {
            statement
                .query_map([project_id], |row| FoundChat::read(row, needle))?
                .filter(|found| {
                    found
                        .as_ref()
                        .map_or(true, |found| found.chat.matched_title)
                })
                .take(MAX_CHAT_SEARCH_RESULTS + 1)
                .collect()
        })
        .db()
}

fn encoded_bytes(value: &impl Serialize) -> AppResult<usize> {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .or_else(|_| refuse("Chat search response could not be encoded"))
}

fn decode_primary_text(payload: &str) -> Option<String> {
    match decode_payload(payload) {
        Ok((NormalizedPayload::Text { text, .. } | NormalizedPayload::UserPrompt { text }, _)) => {
            Some(text.as_str().to_owned())
        }
        Ok((NormalizedPayload::ExtensionMessage { text, .. }, _)) => Some(text.as_str().to_owned()),
        _ => None,
    }
}

fn snippet(text: &str, match_start: usize) -> String {
    if text.len() <= MAX_CHAT_SEARCH_SNIPPET_BYTES {
        return text.into();
    }
    let match_start = match_start.min(text.len());
    let mut start = match_start.saturating_sub(MAX_CHAT_SEARCH_SNIPPET_BYTES / 2);
    while start < match_start && !text.is_char_boundary(start) {
        start += 1;
    }
    let mut end = (start + MAX_CHAT_SEARCH_SNIPPET_BYTES).min(text.len());
    while end > start && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[start..end].into()
}
