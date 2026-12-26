//! Shared-diff host wiring for inline line comments (`R04`) and the expanded floating Ask
//! pill (`R05`).

use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::input::Input;
use gpui_component::{IconName, Sizable as _, h_flex};
use sage_domain::resource::ResourceRef;

use crate::editor::diff_surface::{CommentDestination, DiffHost, DiffSurface};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::tinted_icon;

use super::AgentRightPane;
use super::header_model::collect_changes;

impl DiffHost for AgentRightPane {
    fn diff_surface(&self) -> &DiffSurface {
        &self.diff_surface
    }

    fn diff_surface_mut(&mut self) -> &mut DiffSurface {
        &mut self.diff_surface
    }

    fn workbench(&self) -> &Entity<WorkbenchState> {
        &self.state
    }

    fn comment_destination(&self) -> CommentDestination {
        CommentDestination::ActiveChat
    }

    fn comment_path(&self, cx: &App) -> String {
        self.name_of_shown_file(cx, |state, file| {
            let project = state.active_project.as_ref();
            state.agent_comment_path(project.map_or("", |project| &project.id), file)
        })
    }

    fn comment_label(&self, cx: &App) -> String {
        self.name_of_shown_file(cx, |state, file| state.disambiguated_tab_title(file, false))
    }
}

impl AgentRightPane {
    fn name_of_shown_file(
        &self,
        cx: &App,
        name: impl Fn(&WorkbenchState, &ResourceRef) -> String,
    ) -> String {
        let state = self.state.read(cx);
        let changes = collect_changes(state, self.scope);
        let shown = changes.get(self.selected_change_idx);
        shown.map_or_else(|| "file".into(), |change| name(state, &change.resource))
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
                let msg = if s.is_read_at_once(cid, &trimmed, false, None) {
                    "Sent message to chat."
                } else {
                    "Queued message for active chat."
                };
                if s.queue_prompt(cid, trimmed, cx) {
                    s.push_toast(msg, false);
                    cx.notify();
                    return true;
                }
                return false;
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
