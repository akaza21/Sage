//! Real Pinned Apps and floating Home suggestions overlay (web history + workspace files) (`GG1`).

use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Task, Window, div, prelude::*, px,
};
use gpui_component::input::InputEvent;
use gpui_component::{h_flex, v_flex};
use sage_workbench_store::PinnedAppRecord;

use crate::browser::{
    OmniboxDecision, OmniboxSuggestion, looks_like_url, query_history_suggestions,
    render_history_suggestion_row, render_site_favicon, resolve_omnibox_input,
};
use crate::file_icons::render_file_icon;
use crate::popover::popover_surface;
use crate::theme::SagePalette;

use super::{AgentRightPane, split_path};

#[derive(Default)]
pub(super) struct NewTabSearchState {
    pub focused: bool,
    pub selected: Option<usize>,
    pub web_suggestions: Vec<OmniboxSuggestion>,
    pub seq: u64,
    pub task: Option<Task<()>>,
}

impl AgentRightPane {
    pub(super) fn on_new_tab_input_event(
        &mut self,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Focus => {
                self.new_tab_search.focused = true;
                self.new_tab_search.selected = None;
                let q = self.new_tab_url_input.read(cx).value().to_string();
                self.refresh_new_tab_suggestions(q, cx);
            }
            InputEvent::Blur => self.close_new_tab_suggestions(cx),
            InputEvent::Change => {
                self.new_tab_search.selected = None;
                let q = self.new_tab_url_input.read(cx).value().to_string();
                if !q.trim().is_empty() {
                    self.file_tree.sync_for_active_project(&self.state, cx);
                    self.file_tree.ensure_flat_index(&self.state, cx);
                }
                if self.new_tab_search.focused {
                    self.refresh_new_tab_suggestions(q, cx);
                } else {
                    cx.notify();
                }
            }
            InputEvent::PressEnter { .. } => self.submit_new_tab_url(window, cx),
        }
    }

    pub(super) fn close_new_tab_suggestions(&mut self, cx: &mut Context<Self>) {
        self.new_tab_search.focused = false;
        self.new_tab_search.selected = None;
        self.new_tab_search.web_suggestions.clear();
        self.new_tab_search.task = None;
        cx.notify();
    }

    fn refresh_new_tab_suggestions(&mut self, query: String, cx: &mut Context<Self>) {
        self.new_tab_search.seq = self.new_tab_search.seq.wrapping_add(1);
        let seq = self.new_tab_search.seq;
        let history = self.state.read(cx).runtime.browsing_history();
        let svg = cx.svg_renderer();
        self.new_tab_search.task = Some(cx.spawn(async move |this, cx| {
            let hits = cx
                .background_executor()
                .spawn(async move {
                    crate::browser::hydrate_favicons_from_history(&history, &svg);
                    query_history_suggestions(&history, &query)
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                crate::browser::flush_dropped_favicons(cx);
                if pane.new_tab_search.seq != seq || !pane.new_tab_search.focused {
                    return;
                }
                pane.new_tab_search.web_suggestions = hits;
                pane.new_tab_search.selected = None;
                cx.notify();
            });
        }));
    }

    fn new_tab_file_match_count(&self, query: &str) -> usize {
        if query.is_empty() || looks_like_url(query) {
            return 0;
        }
        self.file_tree
            .flat_index
            .iter()
            .filter(|e| e.resource.relative_path.to_lowercase().contains(query))
            .take(6)
            .count()
    }

    pub(super) fn submit_new_tab_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.new_tab_url_input.read(cx).value().trim().to_owned();
        let lower = query.to_lowercase();
        let web_len = self.new_tab_search.web_suggestions.len();
        if let Some(sel) = self.new_tab_search.selected {
            if let Some(web) = self.new_tab_search.web_suggestions.get(sel).cloned() {
                self.close_new_tab_suggestions(cx);
                self.new_tab_url_input
                    .update(cx, |input, cx| input.set_value("", window, cx));
                self.open_browser_url(web.url, window, cx);
                return;
            }
            let file_idx = sel.saturating_sub(web_len);
            if !lower.is_empty()
                && !looks_like_url(&query)
                && let Some(res) = self
                    .file_tree
                    .flat_index
                    .iter()
                    .filter(|e| e.resource.relative_path.to_lowercase().contains(&lower))
                    .nth(file_idx)
                    .map(|e| e.resource.clone())
            {
                self.close_new_tab_suggestions(cx);
                self.new_tab_url_input
                    .update(cx, |input, cx| input.set_value("", window, cx));
                self.state
                    .update(cx, |s, cx| s.open_file_in_editor(res, cx));
                return;
            }
        }
        if query.is_empty() {
            return;
        }
        if !looks_like_url(&query)
            && let Some(res) = self
                .file_tree
                .flat_index
                .iter()
                .find(|e| e.resource.relative_path.to_lowercase().contains(&lower))
                .map(|e| e.resource.clone())
        {
            self.close_new_tab_suggestions(cx);
            self.new_tab_url_input
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.state
                .update(cx, |s, cx| s.open_file_in_editor(res, cx));
            return;
        }
        let engine = self.state.read(cx).browser_prefs.search_engine;
        self.close_new_tab_suggestions(cx);
        self.new_tab_url_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        match resolve_omnibox_input(&query, None, engine) {
            OmniboxDecision::Navigate(url) => self.open_browser_url(url, window, cx),
            OmniboxDecision::Refused(msg) => self.artifact_toast(msg, true, cx),
        }
    }

    pub(super) fn step_new_tab_search(&mut self, delta: isize, cx: &mut Context<Self>) {
        let query = self
            .new_tab_url_input
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let total =
            self.new_tab_search.web_suggestions.len() + self.new_tab_file_match_count(&query);
        if total == 0 {
            self.new_tab_search.selected = None;
            return;
        }
        let next = match self.new_tab_search.selected {
            Some(cur) => (cur as isize + delta).rem_euclid(total as isize) as usize,
            None if delta < 0 => total - 1,
            None => 0,
        };
        self.new_tab_search.selected = Some(next);
        cx.notify();
    }
}

pub(super) fn render_new_tab_suggestions_overlay(
    pane: &AgentRightPane,
    query: &str,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Option<AnyElement> {
    let web_hits = &pane.new_tab_search.web_suggestions;
    let file_hits: Vec<_> = if !query.is_empty() && !looks_like_url(query) {
        pane.file_tree
            .flat_index
            .iter()
            .filter(|e| e.resource.relative_path.to_lowercase().contains(query))
            .take(6)
            .collect()
    } else {
        Vec::new()
    };
    if web_hits.is_empty() && file_hits.is_empty() {
        return None;
    }
    let selected = pane.new_tab_search.selected;
    let hover = p.row_hover;
    let mut box_el = popover_surface(p)
        .debug_selector(|| "rp-nt-suggestions".into())
        .w_full()
        .p(px(4.0))
        .gap(px(2.0));

    for (idx, item) in web_hits.iter().enumerate() {
        let target = item.url.clone();
        let ent = cx.entity();
        let ent_hover = cx.entity();
        box_el = box_el.child(
            render_history_suggestion_row(
                SharedString::from(format!("rp-nt-web-hit-{idx}")),
                item,
                selected == Some(idx),
                p,
            )
            .on_mouse_move(move |_, _, cx| {
                ent_hover.update(cx, |this, cx| {
                    if this.new_tab_search.selected != Some(idx) {
                        this.new_tab_search.selected = Some(idx);
                        cx.notify();
                    }
                });
            })
            .on_click(move |_, window, cx| {
                let url = target.clone();
                ent.update(cx, |this, cx| {
                    this.close_new_tab_suggestions(cx);
                    this.new_tab_url_input
                        .update(cx, |inp, cx| inp.set_value("", window, cx));
                    this.open_browser_url(url, window, cx);
                });
            }),
        );
    }

    let web_len = web_hits.len();
    for (offset, entry) in file_hits.into_iter().enumerate() {
        let idx = web_len + offset;
        let res = entry.resource.clone();
        let st = pane.state.clone();
        let ent = cx.entity();
        let ent_click = cx.entity();
        let (name, dir) = split_path(&entry.resource.relative_path);
        box_el = box_el.child(
            h_flex()
                .id(SharedString::from(format!("rp-nt-hit-{offset}")))
                .debug_selector(move || format!("rp-nt-hit-{offset}"))
                .h(px(30.0))
                .px(px(8.0))
                .gap(px(8.0))
                .rounded(px(6.0))
                .items_center()
                .cursor_pointer()
                .when(selected == Some(idx), |s| s.bg(p.row_selected))
                .hover(move |s| s.bg(hover))
                .on_mouse_move(move |_, _, cx| {
                    ent.update(cx, |this, cx| {
                        if this.new_tab_search.selected != Some(idx) {
                            this.new_tab_search.selected = Some(idx);
                            cx.notify();
                        }
                    });
                })
                .on_click(move |_, window, cx| {
                    let r = res.clone();
                    ent_click.update(cx, |this, cx| {
                        this.close_new_tab_suggestions(cx);
                        this.new_tab_url_input
                            .update(cx, |inp, cx| inp.set_value("", window, cx));
                    });
                    st.update(cx, |s, cx| s.open_file_in_editor(r, cx));
                })
                .child(render_file_icon(&entry.resource.relative_path, 13.0, p))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(p.text_primary)
                        .truncate()
                        .child(name.to_owned()),
                )
                .when(!dir.is_empty(), |d| {
                    d.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(p.text_muted)
                            .child(dir.to_owned()),
                    )
                }),
        );
    }

    Some(
        gpui::deferred(
            div()
                .absolute()
                .top(px(46.0))
                .left_0()
                .right_0()
                .child(box_el),
        )
        .with_priority(2)
        .into_any_element(),
    )
}

pub(super) fn render_pinned_apps(
    pinned_apps: &[PinnedAppRecord],
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Div {
    let mut section = v_flex().gap(px(4.0));
    if pinned_apps.is_empty() {
        return section.child(
            div()
                .px(px(10.0))
                .py(px(8.0))
                .text_size(px(12.0))
                .text_color(p.text_muted)
                .child("No pinned URLs yet — enter a URL above."),
        );
    }
    for (idx, app) in pinned_apps.iter().take(8).enumerate() {
        let url = app.url.clone();
        let ent = cx.entity();
        section = section.child(
            h_flex()
                .id(SharedString::from(format!("rp-nt-pin-{idx}")))
                .h(px(36.0))
                .px(px(10.0))
                .gap(px(10.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .hover(|h| h.bg(p.row_hover))
                .on_click(move |_, window, cx| {
                    let target = url.clone();
                    ent.update(cx, |pane, cx| pane.open_browser_url(target, window, cx));
                })
                .child(render_site_favicon(Some(&app.url), 14.0, p.text_muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.5))
                        .text_color(p.text_body)
                        .child(app.title.clone()),
                )
                .child(
                    div()
                        .max_w(px(180.0))
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(p.text_muted)
                        .child(app.url.clone()),
                ),
        );
    }
    section
}
