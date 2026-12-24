use gpui::{
    AnyView, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{h_flex, tooltip::Tooltip, v_flex};
use sage_acp_store::ListedThread;

use super::thread_agent;
use crate::shell::chat_search_text::first_line;
use crate::state::WorkbenchState;
use crate::ui::{Status, status_label};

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
            agent: thread_agent(state, thread),
            result: result.map(|result| first_line(&result.text).into()),
            failed: result.is_some_and(|result| result.failed),
        }
    }
}

pub(super) fn build_hover_overview(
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
            .text_size(px(12.0))
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .line_clamp(2)
                    .child(shown.title.clone()),
            )
            .child(
                h_flex()
                    .gap(px(7.0))
                    .text_color(palette.text_muted)
                    .map(|row| match shown.status {
                        Some(status) => {
                            row.child(status_label("hover-overview-status", status, &palette))
                        }
                        None => row.child("Not started"),
                    })
                    .children(shown.agent.clone().map(|agent| format!("· {agent}"))),
            )
            .children(shown.result.clone().map(|result| {
                div()
                    .line_clamp(3)
                    .text_color(if shown.failed {
                        palette.danger
                    } else {
                        palette.text_secondary
                    })
                    .child(result)
            }))
    }
}
