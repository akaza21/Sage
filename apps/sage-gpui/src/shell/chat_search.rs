use std::collections::HashMap;
use std::collections::hash_map::Entry;

use sage_db::database::Database;
use sage_domain::project::{AgentRailChat, ProjectListItem};
use sage_host_protocol::id::HostId;
use sage_workbench_store::{ProjectChatSearchRequest, SearchedTexts, search_project_chats};
use sage_workspace::search::SearchControl;

use super::chat_search_text::{ChatSearchHitRow, clean_search_snippet_markdown};
use super::titlebar_parts::{display_chat_title, named_by_text};
use crate::runtime::BackendRuntime;
use crate::state::WorkbenchState;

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

fn hit_row(project: &ProjectListItem, chat_id: &str, title: &str) -> ChatSearchHitRow {
    let project_name = match project.name.trim() {
        "" => "No project".to_owned(),
        _ => project.name.clone(),
    };
    ChatSearchHitRow {
        project_id: project.id.clone(),
        project_name,
        chat_id: chat_id.to_owned(),
        title: display_chat_title(title),
        snippet: None,
        updated_at: 0,
        matched_title: false,
    }
}

fn title_matches(project: &ProjectListItem, needle: &str) -> Vec<ChatSearchHitRow> {
    let rows = project.rail_chats.iter().map(|chat| ChatSearchHitRow {
        updated_at: chat.updated_at.unwrap_or(0),
        matched_title: true,
        ..hit_row(project, &chat.id, &chat.title)
    });
    rows.filter(|row| {
        row.title.to_lowercase().contains(needle)
            || row.project_name.to_lowercase().contains(needle)
    })
    .collect()
}

fn best_first(mut rows: Vec<ChatSearchHitRow>) -> Vec<ChatSearchHitRow> {
    rows.sort_by(|a, b| {
        (b.matched_title, b.updated_at)
            .cmp(&(a.matched_title, a.updated_at))
            .then_with(|| a.chat_id.cmp(&b.chat_id))
    });
    rows.truncate(MAX_CHAT_SEARCH_RESULTS);
    rows
}

fn text_matches(
    database: &Database,
    project: &ProjectListItem,
    query: &str,
    needle: &str,
) -> (Vec<ChatSearchHitRow>, SearchedTexts) {
    let listed: HashMap<&str, _> = (project.rail_chats.iter())
        .map(|chat| (chat.id.as_str(), chat))
        .collect();
    let request = ProjectChatSearchRequest {
        project_id: project.id.clone(),
        project_generation: 0,
        expected_transition_epoch: 0,
        query: query.to_owned(),
    };
    let (found, searched) = search_project_chats(database, &request).map_or_else(
        |_| (Vec::new(), SearchedTexts::Failed),
        |it| (it.results, it.searched),
    );
    let found = found.into_iter().map(|hit| {
        let listed = listed.get(hit.chat_id.as_str());
        let title = match hit.title.trim() {
            "" => listed.map_or("", |chat| &chat.title),
            _ => &hit.title,
        };
        ChatSearchHitRow {
            snippet: (hit.snippet.as_deref()).and_then(|text| extract_snippet(text, needle)),
            updated_at: hit.updated_at,
            matched_title: hit.matched_title,
            ..hit_row(project, &hit.chat_id, title)
        }
    });
    (found.collect(), searched)
}

pub(super) fn search_chats_for_host(
    runtime: &BackendRuntime,
    host_id: HostId,
    projects: &[ProjectListItem],
    query: &str,
    control: &SearchControl,
) -> (Vec<ChatSearchHitRow>, SearchedTexts) {
    if host_id.is_remote() {
        let hits = runtime.search_chats_full_text_for_host(
            host_id,
            projects,
            query,
            MAX_CHAT_SEARCH_RESULTS,
        );
        return (best_first(hits), SearchedTexts::All);
    }
    search_chats(runtime.engine().database(), projects, query, control)
}

pub(super) fn search_chats(
    database: &Database,
    projects: &[ProjectListItem],
    query: &str,
    control: &SearchControl,
) -> (Vec<ChatSearchHitRow>, SearchedTexts) {
    let query = query.trim();
    let needle = query.to_lowercase();
    let (mut found, mut searched) = (Vec::new(), SearchedTexts::All);
    for project in projects.iter().take_while(|_| !control.is_cancelled()) {
        let (texts, searched_here) = text_matches(database, project, query, &needle);
        searched = searched.max(searched_here);
        found.extend(title_matches(project, &needle));
        found.extend(texts);
    }
    (best_first(one_per_chat(found)), searched)
}

fn one_per_chat(hits: impl IntoIterator<Item = ChatSearchHitRow>) -> Vec<ChatSearchHitRow> {
    let mut by_chat: HashMap<String, ChatSearchHitRow> = HashMap::new();
    for hit in hits {
        match by_chat.entry(hit.chat_id.clone()) {
            Entry::Vacant(place) => {
                place.insert(hit);
            }
            Entry::Occupied(mut row) => {
                let row = row.get_mut();
                row.snippet = row.snippet.take().or(hit.snippet);
                row.matched_title |= hit.matched_title;
                row.updated_at = row.updated_at.max(hit.updated_at);
            }
        }
    }
    by_chat.into_values().collect()
}

fn unsent_matches(state: &WorkbenchState, needle: &str) -> Vec<ChatSearchHitRow> {
    let projects = state.all_chat_containers();
    let chats = projects.flat_map(|project| project.rail_chats.iter().map(move |it| (project, it)));
    let row = |(project, chat): (&ProjectListItem, &AgentRailChat)| {
        let text = state.typed_text(&chat.id);
        let found = !needle.is_empty() && text.to_lowercase().contains(needle);
        found.then(|| ChatSearchHitRow {
            updated_at: chat.updated_at.unwrap_or(0),
            snippet: extract_snippet(&text, needle).map(|text| format!("Not sent: {text}")),
            ..hit_row(project, &chat.id, &chat.title)
        })
    };
    chats.filter_map(row).collect()
}

fn names_by_text(state: &WorkbenchState) -> HashMap<String, String> {
    let chats = state.all_chat_containers().flat_map(|it| &it.rail_chats);
    let nameless = chats.filter(|chat| display_chat_title(&chat.title) == "New chat");
    let name = |chat: &AgentRailChat| named_by_text(&chat.title, &state.typed_text(&chat.id));
    nameless.map(|chat| (chat.id.clone(), name(chat))).collect()
}

#[derive(Default)]
pub(super) struct ChatSearchState {
    pub(super) query: String,
    pub(super) results: Vec<ChatSearchHitRow>,
    pub(super) is_pending: bool,
    pub(super) searched: SearchedTexts,
    unsent: Vec<ChatSearchHitRow>,
    names: HashMap<String, String>,
}

impl ChatSearchState {
    pub(super) fn begin(&mut self, state: &WorkbenchState, query: String) {
        let needle = query.trim().to_lowercase();
        self.unsent = unsent_matches(state, &needle);
        self.names = names_by_text(state);
        let projects = state.all_chat_containers();
        let titles = projects.flat_map(|project| title_matches(project, &needle));
        self.results = self.with_unsent(titles);
        self.is_pending = !needle.is_empty();
        self.searched = SearchedTexts::All;
        self.query = query;
    }

    pub(super) fn show(
        &mut self,
        (results, searched): (Vec<ChatSearchHitRow>, SearchedTexts),
        is_pending: bool,
    ) {
        self.results = self.with_unsent(results);
        self.searched = searched;
        self.is_pending = is_pending;
    }

    fn with_unsent(
        &self,
        found: impl IntoIterator<Item = ChatSearchHitRow>,
    ) -> Vec<ChatSearchHitRow> {
        let mut rows = best_first(one_per_chat(self.unsent.iter().cloned().chain(found)));
        for row in &mut rows {
            if let Some(name) = self.names.get(&row.chat_id) {
                row.title.clone_from(name);
            }
        }
        rows
    }
}
