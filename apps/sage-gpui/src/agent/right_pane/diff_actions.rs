//! Inline diff line comment box (`R04`) and expanded floating Ask pill (`R05`).

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use crate::state::DRAFT_CHAT_KEY;
use crate::theme::SagePalette;

use super::changes::collect_changes;
use super::{AgentRightPane, split_path};

impl AgentRightPane {
    pub(super) fn submit_inline_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, line_no)) = self.comment_line else {
            return;
        };
        let body = self.comment_input.read(cx).value().trim().to_owned();
        if body.is_empty() {
            return;
        }
        let rel = collect_changes(self.state.read(cx), self.scope)
            .get(self.selected_change_idx)
            .map(|c| c.resource.relative_path.clone())
            .unwrap_or_else(|| "file".into());
        let label = format!("Comment · {}:{line_no}", split_path(&rel).0);
        let payload = format!("{rel}:{line_no}\n{body}");
        let attached = self.state.update(cx, |s, cx| {
            let chat_key = s
                .active_chat_id
                .clone()
                .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
            let ok = s.push_context_chip(&chat_key, label.clone(), payload, cx);
            if ok {
                s.push_toast(format!("Attached {label} to composer."), false);
                cx.notify();
            }
            ok
        });
        if attached {
            self.comment_input
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.comment_line = None;
            cx.notify();
        }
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

pub(super) fn render_inline_comment_box(
    pane: &AgentRightPane,
    line_no: u32,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let e_cancel = cx.entity();
    let e_send = cx.entity();
    v_flex()
        .mx(px(10.0))
        .my(px(6.0))
        .ml(px(34.0))
        .rounded(px(10.0))
        .bg(p.composer)
        .border_1()
        .border_color(p.accent)
        .child(
            div()
                .px(px(10.0))
                .pt(px(8.0))
                .pb(px(4.0))
                .child(Input::new(&pane.comment_input).small().appearance(false)),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .px(px(10.0))
                .pb(px(8.0))
                .pt(px(2.0))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(11.5))
                        .text_color(p.text_muted)
                        .child(format!("Goes to the agent with line {line_no}")),
                )
                .child(
                    div()
                        .id("rp-comment-cancel")
                        .h(px(26.0))
                        .px(px(10.0))
                        .rounded(px(7.0))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .text_color(p.text_secondary)
                        .hover(|h| h.bg(p.row_hover))
                        .on_click(move |_, _, cx| {
                            e_cancel.update(cx, |t, cx| {
                                t.comment_line = None;
                                cx.notify();
                            });
                        })
                        .child("Cancel"),
                )
                .child(
                    div()
                        .id("rp-comment-submit")
                        .h(px(26.0))
                        .px(px(12.0))
                        .rounded(px(7.0))
                        .bg(p.accent)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_inverse)
                        .on_click(move |_, w, cx| {
                            e_send.update(cx, |t, cx| t.submit_inline_comment(w, cx));
                        })
                        .child("Comment"),
                ),
        )
        .into_any_element()
}
