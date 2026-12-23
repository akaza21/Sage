use gpui::{
    Context, Div, InteractiveElement as _, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
    relative,
};
use gpui_component::input::Input;
use gpui_component::scroll::{ScrollableElement as _, Scrollbar, ScrollbarMode};
use gpui_component::{IconName, Sizable as _, StyledExt as _, h_flex, v_flex};

use super::arrived::choice_surface;
use super::content::{quiet_button, tick};
use super::{Layer, MAX_UP_NEXT, Notch};
use crate::requests::{RequestCard, RequestChoice};
use crate::theme::{MONO_FONT_FAMILY, SagePalette};
use crate::ui::Status;

impl Notch {
    pub(super) fn render_open(
        &self,
        layer: &Layer,
        card: &RequestCard,
        palette: &SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let seq = layer.seq;
        let row = || div().pl(px(18.0)).pr(px(14.0));
        let height = f32::from(window.viewport_size().height);
        let question = row()
            .relative()
            .mt(px(10.0))
            .child(
                v_flex()
                    .id(("notch-text", seq))
                    .max_h(px(height * 0.3))
                    .overflow_y_scroll()
                    .track_scroll(&layer.text_scroll)
                    .pr(px(10.0))
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(17.0))
                            .line_height(px(24.0))
                            .font_medium()
                            .text_color(palette.text_primary)
                            .child(card.question.clone()),
                    )
                    .when(!card.context.is_empty(), |text| {
                        text.child(
                            div()
                                .text_size(px(12.5))
                                .line_height(px(19.0))
                                .text_color(palette.text_secondary)
                                .when(card.context_is_code, |context| {
                                    context.font_family(MONO_FONT_FAMILY).text_size(px(12.0))
                                })
                                .child(card.context.clone()),
                        )
                    }),
            )
            .child(
                div().absolute().inset_0().child(
                    Scrollbar::vertical(&layer.text_scroll)
                        .id(("notch-text-scrollbar", seq))
                        .mode(ScrollbarMode::Always),
                ),
            );
        let choices = card
            .choices
            .iter()
            .enumerate()
            .map(|(index, choice)| self.render_choice(seq, index, choice, card, palette, cx));
        let choices = row().mt(px(12.0)).child(
            v_flex()
                .id(("notch-choices", seq))
                .max_h(px(height * 0.28))
                .overflow_y_scrollbar()
                .gap(px(6.0))
                .children(choices),
        );
        let mut rows = vec![question, choices];
        if card.takes_reply {
            rows.push(row().child(self.render_reply(seq, palette, cx)));
        }
        rows.push(
            row()
                .mt(px(8.0))
                .pb(px(8.0))
                .child(self.render_up_next(seq, palette, cx)),
        );
        rows
    }

    pub(super) fn render_choice(
        &self,
        seq: u64,
        index: usize,
        choice: &RequestChoice,
        card: &RequestCard,
        palette: &SagePalette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let picked = seq == self.layer.seq && self.picked == Some(index);
        let primary = index == 0 && card.suggests_first;
        let key_border = if primary {
            palette.text_inverse.opacity(0.25)
        } else {
            palette.hairline_strong
        };
        choice_surface(
            h_flex().id(("notch-choice", index)),
            choice,
            primary,
            palette,
        )
        .debug_selector(move || format!("notch-choice-{index}"))
        .w_full()
        .min_h(px(34.0))
        .py(px(6.0))
        .flex_shrink_0()
        .pl(px(12.0))
        .pr(px(10.0))
        .gap(px(8.0))
        .rounded(px(8.0))
        .text_size(px(13.0))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(choice.label.clone())
                .when(!choice.detail.is_empty(), |text| {
                    let detail = div().text_size(px(12.0)).opacity(0.7);
                    text.child(detail.child(choice.detail.clone()))
                }),
        )
        .map(|button| match index {
            _ if picked => button.child(tick(primary, palette)),
            0..=8 => button.child(
                h_flex()
                    .justify_center()
                    .flex_shrink_0()
                    .min_w(px(20.0))
                    .h(px(20.0))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(key_border)
                    .text_size(px(11.0))
                    .child((index + 1).to_string()),
            ),
            _ => button,
        })
        .on_click(cx.listener(move |this, _, window, cx| this.choose(seq, index, window, cx)))
    }

    pub(super) fn render_reply(
        &self,
        seq: u64,
        palette: &SagePalette,
        cx: &mut Context<Self>,
    ) -> Div {
        v_flex()
            .mt(px(10.0))
            .gap(px(4.0))
            .child(
                h_flex()
                    .h(px(34.0))
                    .pl(px(14.0))
                    .pr(px(4.0))
                    .gap(px(8.0))
                    .rounded_full()
                    .border_1()
                    .border_color(palette.hairline_strong)
                    .bg(palette.input_bg)
                    .when(seq == self.layer.seq, |pill| {
                        pill.child(
                            div()
                                .debug_selector(|| "notch-reply".into())
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&self.reply).small().appearance(false).p_0()),
                        )
                    })
                    .child(
                        quiet_button("notch-send-reply", IconName::ArrowUp, "Send reply", palette)
                            .size(px(24.0))
                            .rounded_full()
                            .bg(palette.row_selected)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.send_reply(window, cx)),
                            ),
                    ),
            )
            .children(self.reply_error.as_ref().map(|error| {
                div()
                    .pl(px(14.0))
                    .text_size(px(12.0))
                    .text_color(palette.danger)
                    .child(error.clone())
            }))
    }

    pub(super) fn render_up_next(
        &self,
        seq: u64,
        palette: &SagePalette,
        cx: &mut Context<Self>,
    ) -> Div {
        let current = self
            .layer
            .request
            .as_ref()
            .map(|(request, _)| &request.request_id);
        let next: Vec<_> = self
            .waiting
            .iter()
            .filter(|(request, _)| Some(&request.request_id) != current)
            .take(MAX_UP_NEXT)
            .collect();
        let hover = palette.row_selected;
        v_flex()
            .when(self.can_undo(), |list| {
                list.child(self.render_sent(palette, cx).h(px(28.0)))
            })
            .when(!self.can_undo() && !next.is_empty(), |list| {
                list.child(
                    h_flex()
                        .h(px(28.0))
                        .text_size(px(12.0))
                        .text_color(palette.text_muted)
                        .child("Up next"),
                )
            })
            .children(next.into_iter().map(|(request, card)| {
                let id = request.request_id.as_str().to_owned();
                let command = card.context.lines().next().filter(|_| card.context_is_code);
                let text = command.unwrap_or(&card.question).to_owned();
                h_flex()
                    .id(SharedString::from(format!("notch-next-{id}")))
                    .h(px(32.0))
                    .px(px(4.0))
                    .gap(px(10.0))
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .tab_index(0)
                    .hover(move |row| row.bg(hover))
                    .focus_visible(move |row| row.bg(hover))
                    .role(Role::Button)
                    .aria_label(format!("{}: {text}", card.title))
                    .text_size(px(13.0))
                    .text_color(palette.text_secondary)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if seq == this.layer.seq {
                            this.open_waiting(&id, window, cx);
                        }
                    }))
                    .child(Status::NeedsInput.icon(palette))
                    .child(div().flex_1().min_w_0().truncate().child(text))
                    .child(
                        div()
                            .max_w(relative(0.4))
                            .truncate()
                            .text_color(palette.text_muted)
                            .child(card.title.clone()),
                    )
            }))
    }
}
