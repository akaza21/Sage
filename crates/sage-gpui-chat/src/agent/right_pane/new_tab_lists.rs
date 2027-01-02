//! Real Pinned Apps and floating Home suggestions overlay (web history + workspace files) (`GG1`).

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Context, Div, InteractiveElement, ParentElement, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Task, Window, prelude::*, px,
};
use gpui_component::input::InputEvent;
use gpui_component::v_flex;
use sage_domain::project::WorkspaceEntry;
use sage_domain::resource::ResourceRef;
use sage_workbench_store::PinnedAppRecord;

use sage_gpui_core::browser::{
    OmniboxDecision, OmniboxSuggestion, flush_dropped_favicons, hydrate_favicons_from_history,
    looks_like_url, query_history_suggestions, render_history_suggestion_row, render_site_favicon,
    resolve_omnibox_input,
};
use sage_gpui_core::file_icons::render_file_icon;
use sage_gpui_core::popover::popover_menu_row_shell;
use sage_gpui_core::theme::SagePalette;

use super::{AgentRightPane, split_path};
use sage_gpui_core::ui::{KeyboardStop as _, toast, words};

const MAX_FILE_HITS: usize = 6;

#[derive(Default)]
pub(super) struct NewTabSearchState {
    pub scroll: ScrollHandle,
    pub focused: bool,
    pub selected: Option<usize>,
    pub brings_into_view: Rc<Cell<bool>>,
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
                self.refresh_new_tab_suggestions(cx);
            }
            InputEvent::Blur => self.close_new_tab_suggestions(cx),
            InputEvent::Change => {
                self.new_tab_search.selected = None;
                if !self.new_tab_query(cx).is_empty() {
                    self.file_tree.sync_for_active_project(&self.state, cx);
                    self.file_tree.ensure_flat_index(&self.state, cx);
                }
                if self.new_tab_search.focused {
                    self.refresh_new_tab_suggestions(cx);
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

    fn leave_new_tab_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_new_tab_suggestions(cx);
        self.new_tab_url_input
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    pub(super) fn new_tab_query(&self, cx: &Context<Self>) -> String {
        let typed = self.new_tab_url_input.read(cx).value();
        typed.trim().to_lowercase()
    }

    fn files_named(&self, query: &str) -> impl Iterator<Item = &WorkspaceEntry> {
        let is_name = !query.is_empty() && !looks_like_url(query);
        let files = is_name.then_some(&self.file_tree.flat_index);
        (files.into_iter().flatten())
            .filter(move |file| file.resource.relative_path.to_lowercase().contains(query))
    }

    fn refresh_new_tab_suggestions(&mut self, cx: &mut Context<Self>) {
        self.new_tab_search.selected = None;
        self.new_tab_search.seq = self.new_tab_search.seq.wrapping_add(1);
        let seq = self.new_tab_search.seq;
        let query = self.new_tab_url_input.read(cx).value().to_string();
        let history = self.state.read(cx).runtime.browsing_history();
        let svg = cx.svg_renderer();
        self.new_tab_search.task = Some(cx.spawn(async move |this, cx| {
            let hits = cx.background_spawn(async move {
                hydrate_favicons_from_history(&history, &svg);
                query_history_suggestions(&history, &query)
            });
            let hits = hits.await;
            let _ = this.update(cx, |pane, cx| {
                flush_dropped_favicons(cx);
                if pane.new_tab_search.seq != seq || !pane.new_tab_search.focused {
                    return;
                }
                pane.new_tab_search.web_suggestions = hits;
                pane.new_tab_search.selected = None;
                cx.notify();
            });
        }));
    }

    pub(super) fn submit_new_tab_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.new_tab_url_input.read(cx).value().trim().to_owned();
        let query = typed.to_lowercase();
        let web_hits = &self.new_tab_search.web_suggestions;
        let selected = self.new_tab_search.selected;
        if let Some(web) = selected.and_then(|at| web_hits.get(at)) {
            return self.open_web_hit(web.url.clone(), window, cx);
        }
        let at = selected.map_or(0, |at| at.saturating_sub(web_hits.len()));
        let file = (self.files_named(&query).nth(at)).or_else(|| self.files_named(&query).next());
        if let Some(file) = file {
            return self.open_file_hit(file.resource.clone(), window, cx);
        }
        if typed.is_empty() {
            return;
        }
        let engine = self.state.read(cx).browser_prefs.search_engine;
        self.leave_new_tab_search(window, cx);
        match resolve_omnibox_input(&typed, None, engine) {
            OmniboxDecision::Navigate(url) => self.open_browser_url(url, window, cx),
            OmniboxDecision::Refused(msg) => toast(&self.state, msg, true, cx),
        }
    }

    fn open_web_hit(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_new_tab_search(window, cx);
        self.open_browser_url(url, window, cx);
    }

    fn open_file_hit(&mut self, file: ResourceRef, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_new_tab_search(window, cx);
        self.state
            .update(cx, |state, cx| state.open_file_in_editor(file, cx));
    }

    fn select_new_tab_hit(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.new_tab_search.selected != Some(index) {
            self.new_tab_search.selected = Some(index);
            cx.notify();
        }
    }

    pub(super) fn step_new_tab_search(&mut self, delta: isize, cx: &mut Context<Self>) {
        let query = self.new_tab_query(cx);
        let files = self.files_named(&query).take(MAX_FILE_HITS).count();
        let total = self.new_tab_search.web_suggestions.len() + files;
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
        self.new_tab_search.brings_into_view.set(true);
        cx.notify();
    }
}

pub(super) fn render_new_tab_suggestions(
    pane: &AgentRightPane,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Option<Div> {
    let query = pane.new_tab_query(cx);
    let web_hits = &pane.new_tab_search.web_suggestions;
    let mut files = pane.files_named(&query).take(MAX_FILE_HITS).peekable();
    if !pane.new_tab_search.focused || (web_hits.is_empty() && files.peek().is_none()) {
        return None;
    }
    let selected = pane.new_tab_search.selected;
    let web_rows = web_hits.iter().enumerate().map(|(idx, item)| {
        let url = item.url.clone();
        let id = SharedString::from(format!("rp-nt-web-hit-{idx}"));
        render_history_suggestion_row(id, item, selected == Some(idx), p)
            .on_mouse_move(cx.listener(move |pane, _, _, cx| pane.select_new_tab_hit(idx, cx)))
            .on_click(cx.listener(move |pane, _, window, cx| {
                pane.open_web_hit(url.clone(), window, cx);
            }))
    });
    let file_rows = files.enumerate().map(|(offset, entry)| {
        let idx = web_hits.len() + offset;
        let file = entry.resource.clone();
        let (name, dir) = split_path(&entry.resource.relative_path);
        popover_menu_row_shell(SharedString::from(format!("rp-nt-hit-{offset}")), p)
            .debug_selector(move || format!("rp-nt-hit-{offset}"))
            .when(selected == Some(idx), |s| s.bg(p.row_selected))
            .on_mouse_move(cx.listener(move |pane, _, _, cx| pane.select_new_tab_hit(idx, cx)))
            .on_click(cx.listener(move |pane, _, window, cx| {
                pane.open_file_hit(file.clone(), window, cx);
            }))
            .child(render_file_icon(&entry.resource.relative_path, 13.0, p))
            .child(words(12.5, p.text_primary, name.to_owned()).truncate())
            .when(!dir.is_empty(), |row| {
                row.child(
                    words(11.0, p.text_muted, dir.to_owned())
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
            })
    });
    let brings_into_view = pane.new_tab_search.brings_into_view.clone();
    let rows = v_flex()
        .on_children_prepainted(move |rows, window, _| {
            if brings_into_view.take()
                && let Some(row) = selected.and_then(|at| rows.get(at))
            {
                window.request_autoscroll(*row);
            }
        })
        .debug_selector(|| "rp-nt-suggestions".into())
        .w_full()
        .gap(px(2.0))
        .children(web_rows)
        .children(file_rows);
    Some(rows)
}

pub(super) fn render_pinned_apps(
    pinned_apps: &[PinnedAppRecord],
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Div {
    let rows = pinned_apps.iter().take(8).enumerate().map(|(idx, app)| {
        let (app_id, url) = (app.id.clone(), app.url.clone());
        popover_menu_row_shell(SharedString::from(format!("rp-nt-pin-{idx}")), p)
            .h(px(36.0))
            .px(px(10.0))
            .gap(px(10.0))
            .rounded(px(8.0))
            .button_stop(app.title.clone(), p)
            .on_click(cx.listener(move |pane, _, window, cx| {
                pane.open_pinned_app(app_id.clone(), url.clone(), window, cx);
            }))
            .child(render_site_favicon(Some(&app.url), 14.0, p.text_muted))
            .child(
                words(12.5, p.text_body, app.title.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .child(
                words(11.5, p.text_muted, app.url.clone())
                    .max_w(px(180.0))
                    .truncate(),
            )
    });
    v_flex().gap(px(4.0)).children(rows)
}
