//! Shared-diff host wiring for inline line comments (`R04`) and the expanded floating Ask
//! pill (`R05`).

use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, h_flex};

use crate::editor::diff_surface::{CommentDestination, DiffHost, DiffSurface};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::AgentRightPane;
use super::changes::collect_changes;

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
        let st = self.state.read(cx);
        let pid = st.active_project.as_ref().map_or("", |p| p.id.as_str());
        collect_changes(st, self.scope)
            .get(self.selected_change_idx)
            .map(|c| st.agent_comment_path(pid, &c.resource))
            .unwrap_or_else(|| "file".into())
    }

    fn comment_label(&self, cx: &App) -> String {
        let st = self.state.read(cx);
        collect_changes(st, self.scope)
            .get(self.selected_change_idx)
            .map(|c| st.disambiguated_tab_title(&c.resource, false))
            .unwrap_or_else(|| "file".into())
    }
}

impl AgentRightPane {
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
                if s.queue_prompt(cid, trimmed, cx) {
                    s.push_toast("Queued message for active chat.", false);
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
    let ent = cx.entity();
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
                .items_center()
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
                        .bg(if has_text { p.accent } else { p.fill_soft })
                        .on_click(move |_, win, cx| {
                            ent.update(cx, |t, cx| t.submit_floating_ask(win, cx));
                        })
                        .child(
                            Icon::new(IconName::ArrowUp)
                                .size(px(14.0))
                                .text_color(if has_text { p.text_inverse } else { p.text_dim }),
                        ),
                ),
        )
        .into_any_element()
}
