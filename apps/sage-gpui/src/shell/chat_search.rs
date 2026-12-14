//! Full-text Chat Search (`Ctrl+K`) querying both chat titles and `chat-search.db` FTS5
//! transcript content across all projects and unscoped chats, displaying normalized titles
//! and matching message snippets.

use std::collections::HashMap;

use sage_db::database::Database;
use sage_domain::project::ProjectListItem;
use sage_workbench_store::{ProjectChatSearchRequest, search_project_chats};

use crate::runtime::BackendRuntime;

pub use super::chat_search_text::ChatSearchHitRow;
use super::chat_search_text::clean_search_snippet_markdown;
use super::titlebar_parts::display_chat_title;

const MAX_CHAT_SEARCH_RESULTS: usize = 60;
const MAX_SNIPPET_CHARS: usize = 128;

fn extract_snippet(raw: &str, needle_lower: &str) -> Option<String> {
    let collapsed = clean_search_snippet_markdown(raw);
    if collapsed.is_empty() {
        return None;
    }
    let chars: Vec<char> = collapsed.chars().collect();
    if chars.len() <= MAX_SNIPPET_CHARS {
        return Some(collapsed);
    }
    let lower = collapsed.to_lowercase();
    let start_char = lower
        .find(needle_lower)
        .map(|byte_idx| lower[..byte_idx].chars().count().saturating_sub(32))
        .unwrap_or(0);
    let end_char = (start_char + MAX_SNIPPET_CHARS).min(chars.len());
    let mut out = String::new();
    if start_char > 0 {
        out.push('…');
    }
    out.extend(&chars[start_char..end_char]);
    if end_char < chars.len() {
        out.push('…');
    }
    Some(out)
}

/// Queries both chat titles and `chat-search.db` full-text transcript content across all
/// project and unscoped containers, stripping `"Chat: "` prefixes from every title.
pub fn search_chats_full_text(
    database: &Database,
    containers: &[ProjectListItem],
    raw_query: &str,
    limit: usize,
) -> Vec<ChatSearchHitRow> {
    let query = raw_query.trim();
    let needle = query.to_lowercase();
    let cap = limit.min(MAX_CHAT_SEARCH_RESULTS);
    if cap == 0 {
        return Vec::new();
    }

    if query.is_empty() {
        let mut rows: Vec<ChatSearchHitRow> = containers
            .iter()
            .flat_map(|project| {
                let proj_label = if project.name.trim().is_empty() {
                    "No project".to_owned()
                } else {
                    project.name.clone()
                };
                project.rail_chats.iter().map(move |chat| ChatSearchHitRow {
                    project_id: project.id.clone(),
                    project_name: proj_label.clone(),
                    chat_id: chat.id.clone(),
                    title: display_chat_title(&chat.title),
                    snippet: None,
                    updated_at: chat.updated_at.unwrap_or(0),
                    matched_title: true,
                })
            })
            .collect();
        rows.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.chat_id.cmp(&b.chat_id))
        });
        rows.truncate(cap);
        return rows;
    }

    let mut by_key: HashMap<(String, String), ChatSearchHitRow> = HashMap::new();
    for project in containers {
        let proj_label = if project.name.trim().is_empty() {
            "No project".to_owned()
        } else {
            project.name.clone()
        };
        let rail_titles: HashMap<&str, (&str, i64)> = project
            .rail_chats
            .iter()
            .map(|c| (c.id.as_str(), (c.title.as_str(), c.updated_at.unwrap_or(0))))
            .collect();

        for chat in &project.rail_chats {
            let title = display_chat_title(&chat.title);
            if title.to_lowercase().contains(&needle) || proj_label.to_lowercase().contains(&needle)
            {
                by_key.insert(
                    (project.id.clone(), chat.id.clone()),
                    ChatSearchHitRow {
                        project_id: project.id.clone(),
                        project_name: proj_label.clone(),
                        chat_id: chat.id.clone(),
                        title,
                        snippet: None,
                        updated_at: chat.updated_at.unwrap_or(0),
                        matched_title: true,
                    },
                );
            }
        }

        let req = ProjectChatSearchRequest {
            project_id: project.id.clone(),
            project_generation: 0,
            expected_transition_epoch: 0,
            query: query.to_owned(),
        };
        if let Ok(resp) = search_project_chats(database, &req) {
            for hit in resp.results {
                let raw_title = if hit.title.trim().is_empty() {
                    rail_titles
                        .get(hit.chat_id.as_str())
                        .map(|(t, _)| *t)
                        .unwrap_or("")
                } else {
                    hit.title.as_str()
                };
                let title = display_chat_title(raw_title);
                let snippet = hit
                    .snippet
                    .as_deref()
                    .and_then(|s| extract_snippet(s, &needle));
                let key = (project.id.clone(), hit.chat_id.clone());
                by_key
                    .entry(key)
                    .and_modify(|existing| {
                        if existing.snippet.is_none() {
                            existing.snippet = snippet.clone();
                        }
                        existing.matched_title |= hit.matched_title;
                        existing.updated_at = existing.updated_at.max(hit.updated_at);
                    })
                    .or_insert_with(|| ChatSearchHitRow {
                        project_id: project.id.clone(),
                        project_name: proj_label.clone(),
                        chat_id: hit.chat_id,
                        title,
                        snippet,
                        updated_at: hit.updated_at,
                        matched_title: hit.matched_title,
                    });
            }
        }

        // Direct case-insensitive FTS5 lookup against `chat-search.db` scoped strictly
        // to live chats in `rail_titles` (so case mismatches like "mermaid" vs "Mermaid"
        // always match and purged/archived chats never leak).
        if let Ok(fts_hits) = database
            .chat_search_index()
            .query(&project.id, query, cap * 4)
        {
            for hit in fts_hits {
                let Some(&(raw_title, updated_at)) = rail_titles.get(hit.chat_id.as_str()) else {
                    continue;
                };
                if !hit.content.to_lowercase().contains(&needle) {
                    continue;
                }
                let snippet = extract_snippet(&hit.content, &needle);
                let title = display_chat_title(raw_title);
                let matched_title = title.to_lowercase().contains(&needle);
                let key = (project.id.clone(), hit.chat_id.clone());
                by_key
                    .entry(key)
                    .and_modify(|existing| {
                        if existing.snippet.is_none() {
                            existing.snippet = snippet.clone();
                        }
                    })
                    .or_insert_with(|| ChatSearchHitRow {
                        project_id: project.id.clone(),
                        project_name: proj_label.clone(),
                        chat_id: hit.chat_id,
                        title,
                        snippet,
                        updated_at,
                        matched_title,
                    });
            }
        }
    }

    let mut rows: Vec<ChatSearchHitRow> = by_key.into_values().collect();
    rows.sort_by(|a, b| {
        b.matched_title
            .cmp(&a.matched_title)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.chat_id.cmp(&b.chat_id))
    });
    rows.truncate(cap);
    rows
}

pub(super) struct PendingChatSearchJob {
    pub search_gen: u64,
    pub runtime: BackendRuntime,
    pub containers: Vec<ProjectListItem>,
    pub query: String,
}

pub(super) struct ChatSearchState {
    query: String,
    results: Vec<ChatSearchHitRow>,
    search_gen: u64,
    search_pending: bool,
}

impl ChatSearchState {
    pub(super) fn new() -> Self {
        Self {
            query: String::new(),
            results: Vec::new(),
            search_gen: 0,
            search_pending: false,
        }
    }

    pub(super) fn clear(&mut self) {
        self.query.clear();
        self.results.clear();
        self.search_gen = self.search_gen.wrapping_add(1);
        self.search_pending = false;
    }

    pub(super) fn results(&self) -> &[ChatSearchHitRow] {
        &self.results
    }

    pub(super) fn query(&self) -> &str {
        &self.query
    }

    pub(super) fn is_pending(&self) -> bool {
        self.search_pending
    }

    pub(super) fn begin_refresh(
        &mut self,
        runtime: BackendRuntime,
        containers: Vec<ProjectListItem>,
        query: String,
    ) -> Option<PendingChatSearchJob> {
        self.query = query.clone();
        self.search_gen = self.search_gen.wrapping_add(1);
        let search_gen = self.search_gen;

        if query.trim().is_empty() {
            self.search_pending = false;
            self.results = search_chats_full_text(
                runtime.database(),
                &containers,
                "",
                MAX_CHAT_SEARCH_RESULTS,
            );
            return None;
        }

        // Immediate title-match preview while FTS5 runs off the UI thread.
        let needle = query.trim().to_lowercase();
        let mut preview = Vec::new();
        for project in &containers {
            let proj_label = if project.name.trim().is_empty() {
                "No project".to_owned()
            } else {
                project.name.clone()
            };
            for chat in &project.rail_chats {
                let title = display_chat_title(&chat.title);
                if title.to_lowercase().contains(&needle)
                    || proj_label.to_lowercase().contains(&needle)
                {
                    preview.push(ChatSearchHitRow {
                        project_id: project.id.clone(),
                        project_name: proj_label.clone(),
                        chat_id: chat.id.clone(),
                        title,
                        snippet: None,
                        updated_at: chat.updated_at.unwrap_or(0),
                        matched_title: true,
                    });
                }
            }
        }
        preview.sort_by_key(|b| std::cmp::Reverse(b.updated_at));
        preview.truncate(MAX_CHAT_SEARCH_RESULTS);
        self.results = preview;
        self.search_pending = true;

        Some(PendingChatSearchJob {
            search_gen,
            runtime,
            containers,
            query,
        })
    }

    pub(super) fn apply_results(&mut self, search_gen: u64, hits: Vec<ChatSearchHitRow>) -> bool {
        if self.search_gen != search_gen {
            return false;
        }
        self.search_pending = false;
        self.results = hits;
        true
    }
}

pub(super) fn run_chat_search_job(job: PendingChatSearchJob) -> Vec<ChatSearchHitRow> {
    search_chats_full_text(
        job.runtime.database(),
        &job.containers,
        &job.query,
        MAX_CHAT_SEARCH_RESULTS,
    )
}
