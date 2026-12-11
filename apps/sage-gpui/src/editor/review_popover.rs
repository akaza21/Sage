//! Editor Mode bounded, dismissible single-chat `ReviewPopover` companion.
//!
//! Renders only as a Floating card, Right-edge docked drawer, or Minimized pill —
//! never a center tab or chat list per `AGENTS.md`. Follow-up prompts route strictly
//! through `WorkbenchState::dispatch_prompt_to_chat` or `WorkbenchState::queue_prompt`.

use gpui::{Context, Entity, Subscription, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_ui_model::EditorChatPopoverMode;

use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::review_bar::scope_resources;
use super::review_parts::{
    compose_with_chips, render_chip_strip, render_pill, resolve_chat_title,
    resolve_latest_turn_summary, set_popover_mode,
};

pub(super) struct ReviewPopover {
    state: Entity<WorkbenchState>,
    followup_input: Entity<InputState>,
    _subs: Vec<Subscription>,
}

impl ReviewPopover {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let followup_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Ask a follow-up…"));
        let input_sub = cx.subscribe_in(
            &followup_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.send_followup(window, cx);
                }
            },
        );
        let state_sub = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            followup_input,
            _subs: vec![input_sub, state_sub],
        }
    }

    fn send_followup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.followup_input.read(cx).value().trim().to_owned();
        let sent = self.state.update(cx, |st, cx| {
            let Some(chat_id) = st.editor_review.session.as_ref().map(|s| s.chat_id.clone()) else {
                return false;
            };
            let composed = compose_with_chips(&raw, st.context_chips_for(&chat_id));
            if composed.trim().is_empty() {
                return false;
            }
            let is_running = st
                .chat_pages
                .get(&chat_id)
                .is_some_and(|l| l.view.cancellable_turn_id.is_some());
            let ok = if is_running {
                let queued = st.queue_prompt(&chat_id, composed, cx);
                if queued {
                    st.push_toast("Queued follow-up for review chat.", false);
                    cx.notify();
                }
                queued
            } else {
                st.dispatch_prompt_to_chat(Some(chat_id.clone()), composed, false, cx)
                    .is_ok()
            };
            if ok {
                st.clear_composer_extras(&chat_id, cx);
            }
            ok
        });
        if sent {
            self.followup_input
                .update(cx, |inp, cx| inp.set_value("", window, cx));
            cx.notify();
        }
    }
}

impl Render for ReviewPopover {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (palette, mode, title, summary, file_count, chat_id, chips) = {
            let st = self.state.read(cx);
            let palette = SagePalette::for_ui_theme(st.theme);
            let Some(session) = st.editor_review.session.as_ref() else {
                return div().into_any_element();
            };
            if session.popover_mode == EditorChatPopoverMode::Closed {
                return div().into_any_element();
            }
            (
                palette,
                session.popover_mode,
                resolve_chat_title(st, &session.chat_id),
                resolve_latest_turn_summary(st, &session.chat_id),
                scope_resources(st, session).len(),
                session.chat_id.clone(),
                st.context_chips_for(&session.chat_id).to_vec(),
            )
        };

        if mode == EditorChatPopoverMode::Pill {
            return render_pill(&self.state, title, palette);
        }

        let is_docked = mode == EditorChatPopoverMode::Docked;
        let swap_mode = if is_docked {
            EditorChatPopoverMode::Floating
        } else {
            EditorChatPopoverMode::Docked
        };
        let (st_swap, st_pill, st_close) =
            (self.state.clone(), self.state.clone(), self.state.clone());

        let header = h_flex()
            .h(px(36.0))
            .px_3()
            .justify_between()
            .gap_2()
            .border_b_1()
            .border_color(palette.hairline)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1p5()
                    .child(
                        Icon::new(IconName::Bot)
                            .xsmall()
                            .text_color(palette.accent_text),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(palette.text_primary)
                            .truncate()
                            .child(title),
                    ),
            )
            .child(
                h_flex()
                    .gap_0p5()
                    .flex_shrink_0()
                    .child(
                        Button::new("rev-pop-swap")
                            .xsmall()
                            .ghost()
                            .compact()
                            .icon(if is_docked {
                                IconName::WindowRestore
                            } else {
                                IconName::PanelRight
                            })
                            .tooltip(if is_docked { "Float" } else { "Dock right" })
                            .on_click(move |_, _, cx| set_popover_mode(&st_swap, swap_mode, cx)),
                    )
                    .child(
                        Button::new("rev-pop-pill")
                            .xsmall()
                            .ghost()
                            .compact()
                            .icon(IconName::Minimize)
                            .tooltip("Minimize to pill")
                            .on_click(move |_, _, cx| {
                                set_popover_mode(&st_pill, EditorChatPopoverMode::Pill, cx);
                            }),
                    )
                    .child(
                        Button::new("rev-pop-close")
                            .xsmall()
                            .ghost()
                            .compact()
                            .icon(IconName::Close)
                            .tooltip("Hide review chat")
                            .on_click(move |_, _, cx| {
                                set_popover_mode(&st_close, EditorChatPopoverMode::Closed, cx);
                            }),
                    ),
            );

        let body = v_flex()
            .flex_1()
            .min_h_0()
            .p_3()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child(format!("Reviewing {file_count} file(s) from this chat")),
            )
            .when_some(summary.prompt, |this, prompt| {
                this.child(
                    div()
                        .p_2()
                        .rounded(px(8.0))
                        .bg(palette.subcard)
                        .border_1()
                        .border_color(palette.hairline)
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child(prompt),
                )
            })
            .child(
                div()
                    .text_xs()
                    .text_color(palette.text_primary)
                    .child(summary.reply),
            )
            .overflow_y_scrollbar()
            .id("rev-popover-body");

        let chip_strip = render_chip_strip(&self.state, &chat_id, chips, palette);
        let footer = v_flex()
            .border_t_1()
            .border_color(palette.hairline)
            .when_some(chip_strip, |this, strip| this.child(strip))
            .child(
                h_flex()
                    .p_2()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.followup_input).small()),
                    )
                    .child(
                        Button::new("rev-pop-send")
                            .small()
                            .primary()
                            .icon(IconName::ArrowUp)
                            .tooltip("Send follow-up")
                            .on_click(cx.listener(|this, _, win, cx| {
                                this.send_followup(win, cx);
                            })),
                    ),
            );

        let container = v_flex()
            .occlude()
            .overflow_hidden()
            .child(header)
            .child(body)
            .child(footer);

        if is_docked {
            container
                .w(px(340.0))
                .h_full()
                .flex_shrink_0()
                .rounded(px(10.0))
                .bg(palette.card)
                .border_1()
                .border_color(palette.hairline)
                .into_any_element()
        } else {
            container
                .w(px(360.0))
                .h(px(380.0))
                .rounded(px(10.0))
                .bg(palette.popover)
                .border_1()
                .border_color(palette.hairline_strong)
                .shadow_lg()
                .into_any_element()
        }
    }
}
