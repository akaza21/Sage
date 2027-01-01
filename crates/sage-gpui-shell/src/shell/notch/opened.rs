use gpui::{
    Context, Div, InteractiveElement as _, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
    relative,
};
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};

use super::{Layer, MAX_UP_NEXT, Notch};
use sage_gpui_chat::requests::{ChoiceMark, RequestCard, choice_row};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{Status, quiet_button, words};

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
        let question = row().mt(px(10.0)).child(layer.text.render(
            ("notch-text", seq),
            card,
            17.0,
            [height * 0.3, height * 0.4],
            cx.entity_id(),
            palette,
        ));
        let offered = layer.text.offered(card).enumerate();
        let choices = offered.map(|(index, choice)| {
            let mark = if seq == self.layer.seq {
                ChoiceMark::of(index, self.selected, self.picked)
            } else {
                ChoiceMark::Number
            };
            let primary = index == 0 && card.suggests_first && choice.is_some();
            let (label, detail) =
                choice.map_or(("Show all", ""), |choice| (&choice.label, &choice.detail));
            choice_row("notch-choice", index, label, detail, primary, mark, palette).on_click(
                cx.listener(move |this, _, window, cx| this.choose(seq, index, false, window, cx)),
            )
        });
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
            .children(
                self.reply_error
                    .as_ref()
                    .map(|error| words(12.0, palette.danger, error.clone()).pl(px(14.0))),
            )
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
        let state = self.state.read(cx);
        let computers: Vec<_> = (next.iter())
            .map(|(_, card)| state.host_display_name(&card.host_id))
            .collect();
        let has_others = !state.hosts.records.is_empty();
        v_flex()
            .when(self.can_undo(), |list| {
                list.child(self.render_sent(palette, cx).h(px(28.0)))
            })
            .when(!self.can_undo() && !next.is_empty(), |list| {
                list.child(
                    h_flex()
                        .h(px(28.0))
                        .text_size(ui_px(12.0))
                        .text_color(palette.text_muted)
                        .child("Up next"),
                )
            })
            .children(
                next.into_iter()
                    .zip(computers)
                    .map(|((request, card), computer)| {
                        let id = request.request_id.as_str().to_owned();
                        let text = card.line();
                        let place = if has_others {
                            format!("{} · {computer}", card.title)
                        } else {
                            card.title.clone()
                        };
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
                            .aria_label(format!("{place}: {text}"))
                            .text_size(ui_px(13.0))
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
                                    .child(place),
                            )
                    }),
            )
    }
}
