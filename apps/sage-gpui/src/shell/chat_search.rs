//! Full-text Chat Search (`Ctrl+K`) querying both chat titles and `chat-search.db` FTS5
//! transcript content across all projects and unscoped chats, displaying normalized titles
//! and matching message snippets.

use std::collections::HashMap;

use gpui::{
    App, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_db::database::Database;
use sage_domain::project::ProjectListItem;
use sage_workbench_store::{ProjectChatSearchRequest, search_project_chats};

use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::overlays::OverlayHost;
use super::titlebar_parts::display_chat_title;

const MAX_CHAT_SEARCH_RESULTS: usize = 60;
const MAX_SNIPPET_CHARS: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatSearchHitRow {
    pub project_id: String,
    pub project_name: String,
    pub chat_id: String,
    pub title: String,
    pub snippet: Option<String>,
    pub updated_at: i64,
    pub matched_title: bool,
}

fn extract_snippet(raw: &str, needle_lower: &str) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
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

pub(super) struct ChatSearchState {
    query: String,
    results: Vec<ChatSearchHitRow>,
    search_gen: u64,
    task: Option<Task<()>>,
}

impl ChatSearchState {
    pub(super) fn new() -> Self {
        Self {
            query: String::new(),
            results: Vec::new(),
            search_gen: 0,
            task: None,
        }
    }

    pub(super) fn clear(&mut self) {
        self.query.clear();
        self.results.clear();
        self.search_gen = self.search_gen.wrapping_add(1);
        self.task = None;
    }

    pub(super) fn results(&self) -> &[ChatSearchHitRow] {
        &self.results
    }

    pub(super) fn refresh(
        &mut self,
        state: &Entity<WorkbenchState>,
        query: String,
        cx: &mut Context<OverlayHost>,
    ) {
        let (runtime, containers) = {
            let s = state.read(cx);
            let containers: Vec<ProjectListItem> = s.all_chat_containers().cloned().collect();
            (s.runtime.clone(), containers)
        };
        self.query = query.clone();
        self.search_gen = self.search_gen.wrapping_add(1);
        let search_gen = self.search_gen;

        if query.trim().is_empty() {
            self.task = None;
            self.results = search_chats_full_text(
                runtime.database(),
                &containers,
                "",
                MAX_CHAT_SEARCH_RESULTS,
            );
            return;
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

        self.task = Some(cx.spawn(async move |this, cx| {
            let hits = cx
                .background_executor()
                .spawn(async move {
                    search_chats_full_text(
                        runtime.database(),
                        &containers,
                        &query,
                        MAX_CHAT_SEARCH_RESULTS,
                    )
                })
                .await;
            let _ = this.update(cx, |host, cx| {
                host.apply_chat_search_results(search_gen, hits, cx);
            });
        }));
    }

    pub(super) fn apply_results(&mut self, search_gen: u64, hits: Vec<ChatSearchHitRow>) -> bool {
        if self.search_gen != search_gen {
            return false;
        }
        self.task = None;
        self.results = hits;
        true
    }
}

pub(super) fn render_chat_search_row(
    ix: usize,
    row: &ChatSearchHitRow,
    selected: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let has_snippet = row.snippet.is_some();
    v_flex()
        .id(("chat-search-row", ix))
        .min_h(if has_snippet { px(48.0) } else { px(34.0) })
        .justify_center()
        .gap(px(2.0))
        .px_2p5()
        .py(if has_snippet { px(6.0) } else { px(4.0) })
        .rounded(px(8.0))
        .cursor_pointer()
        .when(selected, |d| d.bg(palette.row_selected))
        .hover(move |s| s.bg(palette.fill_soft))
        .on_click(on_click)
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .flex_1()
                        .min_w_0()
                        .child(
                            Icon::new(IconName::Bot)
                                .xsmall()
                                .text_color(palette.text_muted),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.text_primary)
                                .truncate()
                                .child(row.title.clone()),
                        ),
                )
                .when(!row.project_name.is_empty(), |d| {
                    d.child(
                        div()
                            .px_1p5()
                            .py(px(1.0))
                            .rounded(px(5.0))
                            .bg(palette.fill_soft)
                            .text_xs()
                            .text_color(palette.text_muted)
                            .flex_shrink_0()
                            .child(row.project_name.clone()),
                    )
                }),
        )
        .when_some(row.snippet.as_ref(), |col, snippet| {
            col.child(
                div()
                    .pl(px(22.0))
                    .text_size(px(11.0))
                    .text_color(palette.text_muted)
                    .truncate()
                    .child(snippet.clone()),
            )
        })
}
