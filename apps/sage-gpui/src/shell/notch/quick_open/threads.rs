use std::collections::BTreeMap;

use gpui::{
    AppContext as _, Context, Div, ParentElement as _, Stateful, StatefulInteractiveElement as _,
    Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{StyledExt as _, h_flex, v_flex};
use sage_acp_protocol::contract::SageChatId;
use sage_workbench_store::SearchedTexts;
use sage_workspace::search::SearchControl;

use super::QuickOpen;
use super::entries::{Entry, Rails};
use crate::shell::chat_search::search_chats_for_host;
use crate::shell::chat_search_text::{highlighted_text, render_chat_search_loading};
use crate::shell::notch::shape::is_narrow;
use crate::state::ActiveOverlay;
use crate::theme::{SagePalette, harness_mark, ui_px};
use crate::ui::words;

const MAX_THREADS: usize = 5;
const MAX_RECENT_THREADS: usize = 3;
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
        let mut rounds = if self.chats.is_pending {
            MAX_SEARCH_ROUNDS
        } else {
            0
        };
        self.list_found(cx);
        let control = SearchControl::default();
        self.text_search = control.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            loop {
                if rounds > 0 {
                    let (runtime, control) = (runtime.clone(), control.clone());
                    let (projects, query) = (projects.clone(), query.clone());
                    let found = cx
                        .background_spawn(async move {
                            search_chats_for_host(&runtime, host_id, &projects, &query, &control)
                        })
                        .await;
                    rounds = match found.1 {
                        SearchedTexts::OutOfTime => rounds - 1,
                        _ => 0,
                    };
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
                if rounds == 0 {
                    return;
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
        let limit = match (self.searches_threads(), query.is_empty()) {
            (true, _) => usize::MAX,
            (false, true) => MAX_RECENT_THREADS,
            (false, false) => MAX_THREADS,
        };
        let hits = &self.chats.results;
        let hits = &hits[..hits.len().min(limit)];
        let mut threads = Entry::threads(hits, query, &self.rails, self.state.read(cx));
        if let Some(first) = threads.first_mut().filter(|_| !self.searches_threads()) {
            first.group = Some("threads".into());
        }
        let entries = self.files.iter().cloned().chain(threads).collect();
        let before = std::mem::replace(&mut self.entries, entries);
        let thread = before.get(self.picked).and_then(Entry::thread);
        let place = match thread.filter(|_| self.picked > 0) {
            Some(thread) => (self.entries.iter())
                .position(|entry| entry.thread() == Some(thread))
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
            .child(
                h_flex()
                    .flex_shrink_0()
                    .justify_end()
                    .w(px(if is_narrow(self.width) { 32.0 } else { 62.0 }))
                    .text_size(ui_px(12.0))
                    .text_color(palette.text_muted)
                    .child(entry.age.clone()),
            )
    }

    pub(super) fn render_threads(&self, field: Div, list: Div, palette: &SagePalette) -> Div {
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
        let pending = self.chats.is_pending;
        let partial = self.chats.searched != SearchedTexts::All && !pending;
        let nothing = (self.entries.is_empty() && !pending && !partial).then(|| match query {
            "" => "No threads yet.".to_owned(),
            _ => format!("Nothing matches “{query}”."),
        });
        let recent = query.is_empty() && !self.entries.is_empty();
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
        v_flex()
            .px(px(6.0))
            .pb(px(8.0))
            .child(field.mb(px(4.0)))
            .children(recent.then(|| line("Recent threads".to_owned())))
            .child(list)
            .children(pending.then(|| render_chat_search_loading(palette)))
            .children(partial.then(|| line(PARTLY_SEARCHED.to_owned())))
            .children(nothing.map(line))
    }
}
