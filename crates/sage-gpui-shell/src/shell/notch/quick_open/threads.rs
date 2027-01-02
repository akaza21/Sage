use std::collections::BTreeMap;

use gpui::{
    AppContext as _, Context, Div, ParentElement as _, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{StyledExt as _, h_flex, v_flex};
use sage_acp_protocol::contract::SageChatId;
use sage_workbench_store::SearchedTexts;
use sage_workspace::search::SearchControl;

use super::QuickOpen;
use super::entries::{Entry, Rails};
use super::recent_searches::render_recent_searches;
use super::scope::{
    SearchScope, artifact_entries, project_entries, render_scope_chips, result_key,
};
use crate::shell::chat_search::search_chats_for_host;
use crate::shell::chat_search_text::{highlighted_text, render_chat_search_loading};
use crate::shell::notch::shape::is_narrow;
use sage_gpui_core::state::ActiveOverlay;
use sage_gpui_core::theme::{SagePalette, harness_mark, ui_px};
use sage_gpui_core::ui::words;

const MAX_THREADS: usize = 5;
const MAX_RECENT_THREADS: usize = 3;
const MAX_ALL_PROJECTS: usize = 4;
const MAX_ALL_ARTIFACTS: usize = 5;
const MAX_ALL_RECENT_ARTIFACTS: usize = 4;
const MAX_SEARCH_ROUNDS: usize = 40;
const PARTLY_SEARCHED: &str = "Not every thread could be searched.";

impl QuickOpen {
    pub(super) fn searches_threads(&self) -> bool {
        self.overlay == ActiveOverlay::ChatSearch
    }

    pub(in crate::shell::notch) fn looks_the_same_for(&self, overlay: ActiveOverlay) -> bool {
        self.searches_threads() == (overlay == ActiveOverlay::ChatSearch)
    }

    pub(super) fn find_threads(&mut self, query: String, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let runtime = state.runtime.clone();
        let host_id = state.active_host_id();
        let projects: Vec<_> = state.all_chat_containers().cloned().collect();
        self.chats.begin(state, query.clone());
        let search_artifacts = matches!(self.scope, SearchScope::All | SearchScope::Artifacts);
        let mut rounds = if self.chats.is_pending {
            MAX_SEARCH_ROUNDS
        } else {
            0
        };
        if self.artifacts_loaded_for.as_deref() != Some(query.as_str()) {
            self.artifacts.clear();
            self.artifacts_loaded_for = None;
        }
        let need_artifacts =
            search_artifacts && self.artifacts_loaded_for.as_deref() != Some(query.as_str());
        if need_artifacts {
            self.start_artifact_search(query.clone(), cx);
        }
        self.list_found(cx);
        let control = SearchControl::default();
        self.text_search = control.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            loop {
                let mut retry_delay = None;
                if rounds > 0 {
                    if control.is_cancelled() {
                        return;
                    }
                    let (runtime, bg_control) = (runtime.clone(), control.clone());
                    let (projects, query) = (projects.clone(), query.clone());
                    let found = cx
                        .background_spawn(async move {
                            search_chats_for_host(&runtime, host_id, &projects, &query, &bg_control)
                        })
                        .await;
                    if control.is_cancelled() {
                        return;
                    }
                    match found.1 {
                        SearchedTexts::OutOfTime => rounds -= 1,
                        SearchedTexts::Indexing => {
                            rounds -= 1;
                            retry_delay = Some(std::time::Duration::from_millis(80));
                        }
                        _ => rounds = 0,
                    }
                    let _ = this.update(cx, |this, cx| {
                        this.chats.show(found, rounds > 0);
                        this.list_found(cx);
                    });
                }
                let Ok(chats) = this.update(cx, |this, cx| this.threads_without_status(cx)) else {
                    return;
                };
                if !chats.is_empty() {
                    let runtime = runtime.clone();
                    let rails = cx
                        .background_spawn(async move { runtime.load_rail_statuses(chats) })
                        .await;
                    let _ = this.update(cx, |this, cx| this.add_statuses(rails, cx));
                }
                if rounds == 0 || control.is_cancelled() {
                    return;
                }
                if let Some(delay) = retry_delay {
                    cx.background_executor().timer(delay).await;
                }
            }
        }));
    }

    pub(super) fn add_statuses(&mut self, rails: Rails, cx: &mut Context<Self>) {
        self.rails.extend(rails);
        self.list_found(cx);
    }

    pub(super) fn threads_without_status(
        &self,
        cx: &gpui::App,
    ) -> BTreeMap<String, Vec<SageChatId>> {
        let mut chats: BTreeMap<_, Vec<_>> = BTreeMap::new();
        if self.state.read(cx).active_host_id().is_remote() {
            return chats;
        }
        for (project, chat) in self.entries.iter().filter_map(Entry::thread) {
            if !self.rails.contains_key(chat)
                && let Ok(chat) = SageChatId::parse(chat)
            {
                chats.entry(project.to_owned()).or_default().push(chat);
            }
        }
        chats
    }

    pub(super) fn list_found(&mut self, cx: &mut Context<Self>) {
        let query = self.chats.query.as_str();
        let trimmed = query.trim();
        let state = self.state.read(cx);
        let show_host = !state.hosts.records.is_empty();
        let hits = &self.chats.results;
        let entries: Vec<Entry> = if !self.searches_threads() {
            let limit = if query.is_empty() {
                MAX_RECENT_THREADS
            } else {
                MAX_THREADS
            };
            let mut threads =
                Entry::threads(&hits[..hits.len().min(limit)], query, &self.rails, state);
            if let Some(first) = threads.first_mut() {
                first.group = Some("threads".into());
            }
            self.files.iter().cloned().chain(threads).collect()
        } else {
            let mut all = Vec::new();
            let push_group = |out: &mut Vec<Entry>, mut items: Vec<Entry>, title: &'static str| {
                if let Some(first) = items.first_mut() {
                    first.group = Some(title.into());
                }
                out.extend(items);
            };
            let empty = trimmed.is_empty();
            let pick = |when_empty: &'static str, when_query: &'static str| {
                if empty { when_empty } else { when_query }
            };
            match self.scope {
                SearchScope::All => {
                    let threads = Entry::threads(
                        &hits[..hits.len().min(MAX_THREADS)],
                        query,
                        &self.rails,
                        state,
                    );
                    push_group(&mut all, threads, pick("Recent threads", "Threads"));
                    if !empty {
                        let mut projects = project_entries(state, trimmed);
                        projects.truncate(MAX_ALL_PROJECTS);
                        push_group(&mut all, projects, "Projects");
                    }
                    let art_cap = if empty {
                        MAX_ALL_RECENT_ARTIFACTS
                    } else {
                        MAX_ALL_ARTIFACTS
                    };
                    let arts = artifact_entries(
                        &self.artifacts[..self.artifacts.len().min(art_cap)],
                        trimmed,
                        show_host,
                    );
                    push_group(&mut all, arts, pick("Recent artifacts", "Artifacts"));
                }
                SearchScope::Threads => push_group(
                    &mut all,
                    Entry::threads(hits, query, &self.rails, state),
                    pick("Recent threads", "Threads"),
                ),
                SearchScope::Artifacts => push_group(
                    &mut all,
                    artifact_entries(&self.artifacts, trimmed, show_host),
                    pick("Recent artifacts", "Artifacts"),
                ),
                SearchScope::Projects => {
                    push_group(&mut all, project_entries(state, trimmed), "Projects");
                }
                SearchScope::Messages if !empty => {
                    let msgs: Vec<_> = hits
                        .iter()
                        .filter(|hit| hit.snippet.is_some())
                        .cloned()
                        .collect();
                    push_group(
                        &mut all,
                        Entry::threads(&msgs, query, &self.rails, state),
                        "Messages",
                    );
                }
                SearchScope::Messages => {}
            }
            all
        };
        let before = std::mem::replace(&mut self.entries, entries);
        let kept = before.get(self.picked).and_then(result_key);
        let place = match kept.filter(|_| self.picked > 0) {
            Some(kept) => (self.entries.iter())
                .position(|entry| result_key(entry).as_ref() == Some(&kept))
                .unwrap_or(0),
            None => self.picked.min(self.entries.len().saturating_sub(1)),
        };
        if self.picked != place {
            self.pick(place, cx);
        }
        cx.notify();
    }

    pub(super) fn render_thread(
        &self,
        index: usize,
        entry: &Entry,
        palette: &SagePalette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mark = entry.mark.as_ref();
        self.row_shell(index, palette, cx)
            .min_h(px(36.0))
            .px(px(10.0))
            .gap(px(10.0))
            .rounded(px(8.0))
            .aria_label(format!("{}, {}", entry.label, entry.detail))
            .children(self.render_icon(entry, palette, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .when(entry.snippet.is_some(), |text| text.py(px(5.0)))
                    .child(
                        h_flex()
                            .gap(px(5.0))
                            .text_size(ui_px(13.5))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(palette.text_primary)
                                    .child(highlighted_text(&entry.label, &entry.matches, palette)),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .max_w(px(self.width * 0.35))
                                    .truncate()
                                    .text_color(palette.text_muted)
                                    .child(entry.detail.clone()),
                            ),
                    )
                    .children(entry.snippet.as_ref().map(|(snippet, matches)| {
                        words(
                            12.0,
                            palette.text_muted,
                            highlighted_text(snippet, matches, palette),
                        )
                        .truncate()
                    })),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .size(px(14.0))
                    .children(mark.map(|mark| harness_mark(mark, 14.0, palette))),
            )
            .when(!entry.age.is_empty(), |row| {
                row.child(
                    h_flex()
                        .flex_shrink_0()
                        .justify_end()
                        .w(px(if is_narrow(self.width) { 32.0 } else { 62.0 }))
                        .text_size(ui_px(12.0))
                        .text_color(palette.text_muted)
                        .child(entry.age.clone()),
                )
            })
    }

    pub(super) fn render_threads(
        &self,
        field: Div,
        list: Div,
        palette: &SagePalette,
        cx: &mut Context<Self>,
    ) -> Div {
        let query = self.chats.query.trim();
        let line = |text: String| {
            h_flex()
                .h(px(28.0))
                .px(px(10.0))
                .text_size(ui_px(12.0))
                .font_medium()
                .text_color(palette.text_muted)
                .child(div().truncate().child(text))
        };
        let chats_pending = self.chats.is_pending
            && matches!(
                self.scope,
                SearchScope::All | SearchScope::Threads | SearchScope::Messages
            );
        let artifacts_loading = matches!(self.scope, SearchScope::All | SearchScope::Artifacts)
            && (self.artifacts_pending > 0
                || self.artifacts_loaded_for.as_deref() != Some(self.chats.query.as_str()));
        let pending = chats_pending || artifacts_loading;
        let partial = self.chats.searched != SearchedTexts::All
            && !pending
            && matches!(
                self.scope,
                SearchScope::All | SearchScope::Threads | SearchScope::Messages
            );
        let nothing =
            (self.entries.is_empty() && !pending && !partial).then(|| match (self.scope, query) {
                (SearchScope::Messages, "") => "Type to search messages.".to_owned(),
                (SearchScope::Artifacts, "") => "No artifacts yet.".to_owned(),
                (SearchScope::Projects, "") => "No projects yet.".to_owned(),
                (_, "") => "No threads yet.".to_owned(),
                _ => format!("Nothing matches “{query}”."),
            });
        let field = field
            .h(px(48.0))
            .pl(px(12.0))
            .pr(px(9.0))
            .border_b_1()
            .border_color(palette.hairline)
            .child(
                h_flex()
                    .h(px(20.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(palette.hairline_strong)
                    .text_size(ui_px(11.0))
                    .text_color(palette.text_secondary)
                    .child("Esc"),
            );
        let weak = cx.weak_entity();
        let chips = render_scope_chips(self.scope, palette, move |scope, _: &mut Window, cx| {
            let _ = weak.update(cx, |this, cx| this.set_scope(scope, cx));
        });
        let recent = (query.is_empty() && !self.recent_searches.items().is_empty()).then(|| {
            let (w_pick, w_rm, w_clr) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
            render_recent_searches(
                self.recent_searches.items(),
                palette,
                move |q, window, cx| {
                    let _ = w_pick.update(cx, |this, cx| this.retype_text(&q, window, cx));
                },
                move |q, _, cx| {
                    let _ = w_rm.update(cx, |this, cx| {
                        let profile = this.state.read(cx).runtime.profile_dir().to_path_buf();
                        if this.recent_searches.remove_and_persist(&q, profile) {
                            cx.notify();
                        }
                    });
                },
                move |_, cx| {
                    let _ = w_clr.update(cx, |this, cx| {
                        let profile = this.state.read(cx).runtime.profile_dir().to_path_buf();
                        if this.recent_searches.clear_and_persist(profile) {
                            cx.notify();
                        }
                    });
                },
            )
        });
        v_flex()
            .px(px(6.0))
            .pb(px(8.0))
            .child(field)
            .child(chips)
            .children(recent)
            .child(list)
            .children(pending.then(|| render_chat_search_loading(palette)))
            .children(partial.then(|| line(PARTLY_SEARCHED.to_owned())))
            .children(nothing.map(line))
    }
}
