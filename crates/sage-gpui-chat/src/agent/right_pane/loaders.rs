//! Async pinned-app and browser helpers plus shared right-pane badge and floating Ask pill.

use gpui::{
    AnyElement, AppContext as _, Context, Div, FontWeight, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{tinted_icon, words};

use super::AgentRightPane;

pub(super) fn search_pill(input: Input, icon_size: f32, p: &SagePalette) -> Div {
    let input = input.appearance(false).bordered(false).p_0();
    h_flex()
        .rounded(px(999.0))
        .bg(p.composer)
        .border_1()
        .child(tinted_icon(IconName::Search, icon_size, p.text_muted).flex_shrink_0())
        .child(div().flex_1().min_w_0().child(input))
}

pub(super) fn empty_state(icon: impl Into<Icon>, msg: &'static str, p: &SagePalette) -> Div {
    v_flex()
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .p(px(20.0))
        .child(tinted_icon(icon, 20.0, p.text_muted))
        .child(
            div()
                .text_size(ui_px(12.0))
                .text_color(p.text_muted)
                .child(msg),
        )
}

pub(super) fn pill_badge(label: String, p: &SagePalette) -> Div {
    words(10.0, p.accent_text, label)
        .px(px(5.0))
        .py(px(1.0))
        .rounded(px(4.0))
        .bg(p.accent_surface)
        .font_weight(FontWeight::SEMIBOLD)
        .flex_shrink_0()
}

impl AgentRightPane {
    pub(super) fn sync_pinned_apps_async(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let runtime = state.runtime.clone();
        let project = state.active_project.as_ref();
        let pid = project.map(|project| project.id.clone());
        let req = (pid.clone(), state.pinned_apps_rev);
        if self.pinned_apps_requested.as_ref() == Some(&req) {
            return;
        }
        self.pinned_apps_requested = Some(req.clone());
        self.pinned_apps_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx.background_spawn(async move { runtime.pinned_apps(pid.as_deref()) });
            let outcome = outcome.await;
            let _ = this.update(cx, |pane, cx| {
                if pane.pinned_apps_requested.as_ref() == Some(&req) {
                    pane.pinned_apps_task = None;
                    match outcome {
                        Ok((_, apps)) => {
                            pane.pinned_apps_cache = apps;
                            cx.notify();
                        }
                        Err(err) => {
                            tracing::warn!(error = %err, "Failed to load pinned web apps");
                        }
                    }
                }
            });
        }));
    }

    pub(super) fn open_browser_url(
        &mut self,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = &self.state;
        let tab = state.update(cx, |state, cx| state.open_or_focus_browser_url(url, cx));
        self.show_opened_tab(tab, window, cx);
    }

    pub(super) fn open_pinned_app(
        &mut self,
        app_id: String,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = &self.state;
        let tab = state.update(cx, |state, cx| {
            state.open_or_focus_pinned_app(app_id, url, cx)
        });
        self.show_opened_tab(tab, window, cx);
    }

    fn show_opened_tab(&mut self, tab: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        if tab.is_some() {
            self.show_opened_site(window, cx);
        }
        cx.notify();
    }

    pub(super) fn submit_floating_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let trimmed = self.ask_input.read(cx).value().trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        let sent = self.state.update(cx, |s, cx| {
            let chat_id = s.active_chat_id.clone();
            if let Some(cid) = chat_id.as_deref()
                && s.chat_pages
                    .get(cid)
                    .is_some_and(|loaded| loaded.view.cancellable_turn_id.is_some())
            {
                return s.queue_comment(cid, trimmed, "message", cx);
            }
            s.dispatch_prompt_to_chat(chat_id, trimmed, false, cx)
                .is_ok()
        });
        if sent {
            self.ask_input
                .update(cx, |input, cx| input.set_value("", window, cx));
            cx.notify();
        }
    }
}

pub(super) fn render_floating_ask_pill(
    pane: &AgentRightPane,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let has_text = !pane.ask_input.read(cx).value().trim().is_empty();
    let (send_bg, send_fg) = if has_text {
        (p.accent, p.text_inverse)
    } else {
        (p.fill_soft, p.text_dim)
    };
    div()
        .absolute()
        .bottom(px(20.0))
        .left_0()
        .right_0()
        .px(px(16.0))
        .flex()
        .justify_center()
        .child(
            h_flex()
                .id("rp-floating-ask-pill")
                .occlude()
                .w(px(520.0))
                .max_w_full()
                .h(px(46.0))
                .pl(px(14.0))
                .pr(px(8.0))
                .gap(px(8.0))
                .rounded_full()
                .bg(p.popover)
                .border_1()
                .border_color(p.hairline_strong)
                .shadow_lg()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&pane.ask_input).small().appearance(false)),
                )
                .child(
                    div()
                        .id("rp-floating-ask-send")
                        .size(px(30.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .bg(send_bg)
                        .on_click(cx.listener(|pane, _, window, cx| {
                            pane.submit_floating_ask(window, cx);
                        }))
                        .child(tinted_icon(IconName::ArrowUp, 14.0, send_fg)),
                ),
        )
        .into_any_element()
}
