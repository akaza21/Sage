use gpui::{
    AnyView, App, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{h_flex, tooltip::Tooltip, v_flex};
use sage_acp_store::ListedThread;

use super::{ChatRow, ThreadSidebar, thread_agent};
use sage_gpui_core::shell_shared::chat_search_text::first_line;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::ui_px;
use sage_gpui_core::ui::{Labeled as _, Status, status_label};

struct HoverOverview {
    state: Entity<WorkbenchState>,
    thread: ListedThread,
    shown: Shown,
    _subscription: Subscription,
}

#[derive(PartialEq)]
struct Shown {
    title: SharedString,
    status: Option<Status>,
    words_without_status: &'static str,
    agent: Option<SharedString>,
    result: Option<SharedString>,
    failed: bool,
}

impl Shown {
    fn new(state: &WorkbenchState, thread: &ListedThread) -> Self {
        let chat_id = thread.thread_id.as_str();
        let summary = state.thread_summary(chat_id);
        let result = summary
            .and_then(|summary| summary.result.as_ref())
            .filter(|result| result.chat_id == chat_id);
        Self {
            title: state.shown_chat_title(chat_id).into(),
            status: state.chat_status(chat_id),
            words_without_status: (state.thread_of_chat(chat_id))
                .map_or("Not started", |row| state.words_without_status(row)),
            agent: thread_agent(state, thread),
            result: result
                .map(|result| first_line(&result.text).into())
                .filter(|line: &SharedString| !line.is_empty()),
            failed: result.is_some_and(|result| result.failed),
        }
    }
}

impl ThreadSidebar {
    pub(super) fn describe_row(&self, row: Stateful<Div>, chat: &ChatRow) -> Stateful<Div> {
        let title = chat.title.clone();
        if chat.chat_id.as_ref().is_some_and(|id| self.has_menu(id)) {
            return row.role(Role::Button).aria_label(title);
        }
        let thread = chat.thread.as_ref();
        let Some(thread) = thread.filter(|_| self.shown.hover_overview).cloned() else {
            return row.labeled(title);
        };
        let state = self.state.clone();
        row.role(Role::Button)
            .aria_label(title)
            .tooltip(move |window, cx| build_hover_overview(&state, &thread, window, cx))
    }
}

fn build_hover_overview(
    state: &Entity<WorkbenchState>,
    thread: &ListedThread,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    state.update(cx, |state, cx| {
        state.ensure_threads([(&*thread.project_id, &*thread.thread_id)], cx);
    });
    let overview = cx.new(|cx| HoverOverview {
        state: state.clone(),
        thread: thread.clone(),
        shown: Shown::new(state.read(cx), thread),
        _subscription: cx.observe(state, |this: &mut HoverOverview, state, cx| {
            let shown = Shown::new(state.read(cx), &this.thread);
            if shown != this.shown {
                this.shown = shown;
                cx.notify();
            }
        }),
    });
    Tooltip::element(move |_, _| overview.clone()).build(window, cx)
}

impl Render for HoverOverview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let shown = &self.shown;
        v_flex()
            .debug_selector(|| "hover-overview".to_owned())
            .w(px(280.0))
            .py(px(5.0))
            .gap(px(5.0))
            .text_size(ui_px(12.0))
            .child(
                div()
                    .text_size(ui_px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(shown.title.clone()),
            )
            .child(
                h_flex()
                    .gap(px(7.0))
                    .text_color(palette.text_muted)
                    .map(|row| match shown.status {
                        Some(status) => row.child(status_label(status, &palette)),
                        None => row.child(shown.words_without_status),
                    })
                    .children(shown.agent.clone().map(|agent| format!("· {agent}"))),
            )
            .children(shown.result.clone().map(|result| {
                div()
                    .line_clamp(3)
                    .text_ellipsis()
                    .text_color(if shown.failed {
                        palette.danger
                    } else {
                        palette.text_secondary
                    })
                    .child(result)
            }))
    }
}
