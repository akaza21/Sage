//! Interactive omnibox input handlers and anchored history suggestions popover (`BP-2`).

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::InputEvent;
use gpui_component::{Icon, IconName, h_flex};

use crate::popover::{popover_menu_row_shell, popover_surface, render_anchored_popover};
use crate::theme::SagePalette;

pub use super::omnibox_rules::{
    MAX_OMNIBOX_SUGGESTIONS, OmniboxDecision, OmniboxSuggestion, UrlSecurityKind,
    format_display_url, looks_like_url, query_history_suggestions, resolve_omnibox_input,
    sanitize_history_url, search_url, url_security_kind,
};
use super::{BrowserPane, EngineSurface};

/// Disposable omnibox suggestions state owned by `BrowserPane` (`BP-2`).
#[derive(Default)]
pub(super) struct OmniboxState {
    pub(super) open: bool,
    pub(super) site_info_open: bool,
    pub(super) suggestions: Vec<OmniboxSuggestion>,
    pub(super) selected: Option<usize>,
    pub(super) task: Option<Task<()>>,
    pub(super) seq: u64,
}

impl BrowserPane {
    pub(super) fn set_url_input_value(
        &mut self,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.programmatic_url_value = Some(value.clone());
        self.url_input
            .update(cx, |input, cx| input.set_value(value, window, cx));
    }

    pub(super) fn sync_render_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_live()
            || self
                .autofill_url
                .as_deref()
                .is_some_and(|url| self.current_url.as_deref() != Some(url))
        {
            self.clear_autofill_state();
        }
        if let Some(url) = self.pending_url_sync.take() {
            self.set_url_input_value(url, window, cx);
        }
        let cur_show_full = self.state.read(cx).browser_prefs.show_full_url;
        if cur_show_full != self.last_show_full_url {
            self.last_show_full_url = cur_show_full;
            self.sync_unfocused_url_display(window, cx);
        }
        if self.ntp.needs_autofocus
            && self.current_url.is_none()
            && matches!(self.surface, EngineSurface::Idle)
        {
            self.ntp.needs_autofocus = false;
            self.ntp_input.update(cx, |inp, cx| inp.focus(window, cx));
        }
        if self.pending_preview_focus && matches!(self.surface, EngineSurface::Live(_)) {
            self.pending_preview_focus = false;
            if !self.url_focused && self.pane_focus.contains_focused(window, cx) {
                window.focus(&self.preview_focus, cx);
            }
        }
        if self.pending_clear_pin_inputs {
            self.pending_clear_pin_inputs = false;
            self.pin_title_input
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.pin_url_input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    pub(super) fn on_url_input_event(
        &mut self,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Focus => {
                self.warm_start(cx);
                if !self.url_focused {
                    self.url_focused = true;
                    if let Some(full) = self.current_url.clone()
                        && self.url_input.read(cx).value().as_str() != full.as_str()
                    {
                        // L1-again: programmatic full-URL expansion on focus must NOT emit a
                        // user-edit change that cancels pending click select-all.
                        self.set_url_input_value(full, window, cx);
                    }
                    let input = self.url_input.clone();
                    let pending_click = self.pending_url_select_all;
                    window.defer(cx, move |_, cx| {
                        input.update(cx, |inp, cx| {
                            let n = inp.text().len();
                            if n > 0 && (pending_click || inp.selected_range().is_empty()) {
                                inp.set_selected_range(0..n, cx);
                            }
                        });
                    });
                }
            }
            InputEvent::Blur => {
                self.url_focused = false;
                self.pending_url_select_all = false;
                self.url_mouse_down_pos = None;
                self.close_omnibox_suggestions(cx);
                self.sync_unfocused_url_display(window, cx);
            }
            InputEvent::Change => {
                let q = self.url_input.read(cx).value().to_string();
                if self.programmatic_url_value.as_deref() == Some(q.as_str()) {
                    self.programmatic_url_value = None;
                    return;
                }
                self.programmatic_url_value = None;
                self.pending_url_select_all = false;
                self.url_mouse_down_pos = None;
                if self.url_focused {
                    self.refresh_omnibox_suggestions(q, cx);
                }
            }
            InputEvent::PressEnter { .. } => {
                self.pending_url_select_all = false;
                let selected_url = self
                    .omnibox
                    .selected
                    .and_then(|idx| self.omnibox.suggestions.get(idx))
                    .map(|s| s.url.clone());
                let raw = self.url_input.read(cx).value().to_string();
                self.close_omnibox_suggestions(cx);
                self.submit_omnibox_input(raw, selected_url, window, cx);
            }
        }
    }

    pub(super) fn on_ntp_input_event(
        &mut self,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                if !self.ntp_input.read(cx).value().trim().is_empty() {
                    self.warm_start(cx);
                }
            }
            InputEvent::PressEnter { .. } => {
                let raw = self.ntp_input.read(cx).value().to_string();
                if !raw.trim().is_empty() {
                    self.ntp_input
                        .update(cx, |inp, cx| inp.set_value("", window, cx));
                    self.submit_omnibox_input(raw, None, window, cx);
                }
            }
            InputEvent::Focus | InputEvent::Blur => {}
        }
    }

    pub(super) fn on_url_bar_key_down(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        if !self.omnibox.open || self.omnibox.suggestions.is_empty() {
            return;
        }
        let len = self.omnibox.suggestions.len();
        match ev.keystroke.key.as_str() {
            "down" => {
                self.omnibox.selected = Some(match self.omnibox.selected {
                    Some(i) => (i + 1) % len,
                    None => 0,
                });
                cx.stop_propagation();
                cx.notify();
            }
            "up" => {
                self.omnibox.selected = Some(match self.omnibox.selected {
                    Some(0) | None => len - 1,
                    Some(i) => i - 1,
                });
                cx.stop_propagation();
                cx.notify();
            }
            "escape" => {
                self.close_omnibox_suggestions(cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    pub(super) fn close_omnibox_suggestions(&mut self, cx: &mut Context<Self>) {
        self.omnibox.open = false;
        self.omnibox.selected = None;
        self.omnibox.suggestions.clear();
        self.omnibox.task = None;
        cx.notify();
    }

    fn refresh_omnibox_suggestions(&mut self, query: String, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() || query.trim().is_empty() {
            self.close_omnibox_suggestions(cx);
            return;
        }
        self.omnibox.seq = self.omnibox.seq.wrapping_add(1);
        let seq = self.omnibox.seq;
        let history = self.state.read(cx).runtime.browsing_history();
        self.omnibox.task = Some(cx.spawn(async move |this, cx| {
            let hits = cx
                .background_executor()
                .spawn(async move { query_history_suggestions(&history, &query) })
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane.omnibox.seq != seq || !pane.url_focused {
                    return;
                }
                pane.omnibox.suggestions = hits;
                pane.omnibox.selected = None;
                pane.omnibox.open = !pane.omnibox.suggestions.is_empty();
                cx.notify();
            });
        }));
    }

    pub(super) fn sync_unfocused_url_display(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.url_focused {
            return;
        }
        let show_full = self.state.read(cx).browser_prefs.show_full_url;
        let target = self
            .current_url
            .as_deref()
            .map(|u| format_display_url(u, show_full))
            .unwrap_or_default();
        if self.url_input.read(cx).value().as_str() != target.as_str() {
            self.set_url_input_value(target, window, cx);
        }
    }

    pub fn submit_omnibox_input(
        &mut self,
        raw: String,
        selected_suggestion: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let engine = self.state.read(cx).browser_prefs.search_engine;
        match resolve_omnibox_input(&raw, selected_suggestion.as_deref(), engine) {
            OmniboxDecision::Navigate(url) => self.load_url(url, window, cx),
            OmniboxDecision::Refused(msg) => {
                self.toast(msg, true, cx);
                cx.notify();
            }
        }
    }
}

pub(super) fn render_omnibox_suggestions(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let selected = pane.omnibox.selected;
    let mut card = popover_surface(&p)
        .w(px(360.0))
        .max_w(px(520.0))
        .p(px(4.0))
        .gap(px(2.0));
    for (idx, item) in pane.omnibox.suggestions.iter().enumerate() {
        let is_sel = selected == Some(idx);
        let target = item.url.clone();
        let host_label = format_display_url(&item.url, false);
        card = card.child(
            popover_menu_row_shell(SharedString::from(format!("browser-omni-hit-{idx}")), &p)
                .debug_selector(move || format!("browser-omni-hit-{idx}"))
                .when(is_sel, |d| d.bg(p.row_selected))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.close_omnibox_suggestions(cx);
                    this.load_url(target.clone(), window, cx);
                }))
                .child(
                    Icon::new(IconName::Globe)
                        .size(px(12.5))
                        .text_color(p.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(p.text_primary)
                        .child(item.title.clone()),
                )
                .child(
                    div()
                        .max_w(px(150.0))
                        .truncate()
                        .text_size(px(11.0))
                        .text_color(p.text_muted)
                        .child(host_label),
                ),
        );
    }
    let anchor = div()
        .absolute()
        .top(px(40.0))
        .left(px(108.0))
        .right(px(64.0));
    let pane_ent = cx.entity().downgrade();
    render_anchored_popover(
        "browser-omnibox-popover",
        anchor,
        h_flex().w_full().child(card.w_full()).into_any_element(),
        move |cx| {
            pane_ent
                .update(cx, |this, cx| {
                    let was = this.omnibox.open;
                    this.close_omnibox_suggestions(cx);
                    was
                })
                .unwrap_or(false)
        },
        cx,
    )
}
