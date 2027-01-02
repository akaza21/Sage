use gpui::{
    AnyElement, Div, Entity, FontFeatures, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Sizable as _, StyledExt as _, h_flex, v_flex};
use sage_acp_protocol::permissions::PermissionDecision;

use super::ChatPane;
use super::approval::resolve_permission;
use super::finished_work::centered_turn_slot;
use super::request_answers::Offer;
use crate::requests::{choice_surface, confirm_badge, offered, tick};
use sage_gpui_core::loading::render_sending_pill;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{Named as _, Status, status_label, words};

pub(super) struct RequestFrame<'a> {
    pub id: String,
    pub selector: &'static str,
    pub question: String,
    pub note: String,
    pub pending_count: usize,
    pub pane: &'a Entity<ChatPane>,
    pub pane_ref: &'a ChatPane,
}

impl RequestFrame<'_> {
    pub(super) fn render(
        self,
        body: impl IntoIterator<Item = AnyElement>,
        palette: &SagePalette,
    ) -> AnyElement {
        let Self {
            id,
            selector,
            question,
            note,
            pending_count,
            pane,
            pane_ref,
        } = self;
        let focus = &pane_ref.approval_focus;
        let (click_focus, key_focus, pane) = (focus.clone(), focus.clone(), pane.clone());
        let card = v_flex()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || selector.into())
            .role(Role::Group)
            .aria_label(question.clone())
            .font_features(FontFeatures::disable_ligatures())
            .min_h_0()
            .overflow_y_scroll()
            .p(px(14.0))
            .gap(px(10.0))
            .rounded(px(12.0))
            .bg(palette.composer)
            .border_1()
            .border_color(palette.hairline_strong)
            .track_focus(focus)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&click_focus, cx);
            })
            .on_key_down(move |event, window, cx| {
                if key_focus.is_focused(window)
                    && pane.update(cx, |pane, cx| pane.request_card_key(event, window, cx))
                {
                    cx.stop_propagation();
                }
            })
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap(px(8.0))
                    .text_size(ui_px(12.0))
                    .text_color(palette.text_muted)
                    .child(status_label(Status::NeedsInput, palette))
                    .child(div().flex_1().min_w_0().truncate().child(note))
                    .when(pending_count > 1, |row| {
                        row.child(format!("1 of {pending_count}"))
                    }),
            )
            .child(
                words(15.0, palette.text_primary, question)
                    .id(SharedString::from(format!("{id}-text")))
                    .debug_selector(|| "request-question".into())
                    .flex_shrink_0()
                    .max_h(px(220.0))
                    .overflow_y_scroll()
                    .line_height(ui_px(22.0))
                    .font_semibold(),
            )
            .children(body);
        centered_turn_slot(card)
            .flex()
            .flex_col()
            .flex_shrink(1.0)
            .min_h_0()
            .pb(px(4.0))
            .into_any_element()
    }
}

pub(super) fn answer_button(
    id: String,
    label: &str,
    detail: &str,
    primary: bool,
    palette: &SagePalette,
) -> Stateful<Div> {
    choice_surface(h_flex().named(id), label, primary, palette)
        .flex_shrink_0()
        .max_w_full()
        .min_h(px(32.0))
        .px(px(13.0))
        .py(px(4.0))
        .gap(px(7.0))
        .rounded(px(8.0))
        .text_size(ui_px(13.0))
        .child(
            v_flex()
                .min_w_0()
                .child(label.to_owned())
                .when(!detail.is_empty(), |text| {
                    let line = div().text_size(ui_px(12.0)).opacity(0.7);
                    text.child(line.child(detail.to_owned()))
                }),
        )
        .when(!detail.is_empty(), |button| {
            button.w_full().aria_description(detail.to_owned())
        })
}

pub(super) fn deny_button(
    id: String,
    label: &str,
    pane: &Entity<ChatPane>,
    offer: &Offer,
    palette: &SagePalette,
) -> Stateful<Div> {
    let (pane, target) = (pane.clone(), offer.target.clone());
    answer_button(id, label, "", false, palette).on_click(move |_, window, cx| {
        cx.stop_propagation();
        pane.update(cx, |pane, cx| {
            pane.return_reply(window, cx);
            resolve_permission(&pane.state, &target, PermissionDecision::DENY, cx);
        });
    })
}

pub(super) fn answer_row() -> Div {
    h_flex().flex_shrink_0().flex_wrap().gap(px(8.0))
}

pub(super) fn offered_answers(
    offer: &Offer,
    pane: &Entity<ChatPane>,
    pane_ref: &ChatPane,
    replying: bool,
    sending: bool,
    palette: &SagePalette,
) -> Div {
    let hides_text = pane_ref.answering.summary.hides_text();
    let choices: Vec<_> = offered(&offer.choices, hides_text).collect();
    let selected = pane_ref.answering.selected(offer, choices.len());
    let picking = pane_ref.answering.picked.is_some();
    let slot_tag = pane_ref.slot.tag();
    let buttons = choices.into_iter().enumerate().map(|(index, choice)| {
        let selected = !replying && index == selected;
        let (name, label, detail) = choice.map_or(("show-all", "Show all", ""), |choice| {
            (&choice.name, &choice.label, &choice.detail)
        });
        let selector = format!(
            "perm-opt-{name}-{}",
            if selected { "selected" } else { "idle" }
        );
        let (number, pane) = (index + 1, pane.clone());
        let id = format!("perm-{slot_tag}-{name}");
        answer_button(id, label, detail, selected, palette)
            .debug_selector(move || selector.clone())
            .aria_keyshortcuts(number.to_string())
            .tooltip(move |window, cx| Tooltip::new(format!("Press {number}")).build(window, cx))
            .when(selected && picking, |button| {
                button.child(tick(true, palette))
            })
            .when(
                selected && choice.is_some_and(|choice| offer.waits_for_enter(&choice.decision)),
                |button| button.child(confirm_badge()),
            )
            .map(|button| {
                if sending {
                    return button.opacity(0.45);
                }
                button.on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    pane.update(cx, |pane, cx| pane.choose(index, false, window, cx));
                })
            })
    });
    answer_row().children(buttons)
}

pub(super) fn text_field(input: &Entity<InputState>, secret: bool, palette: &SagePalette) -> Div {
    h_flex()
        .flex_1()
        .min_w_0()
        .h(px(32.0))
        .px(px(2.0))
        .rounded(px(8.0))
        .bg(palette.card)
        .border_1()
        .border_color(palette.hairline)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            Input::new(input)
                .appearance(false)
                .bordered(false)
                .small()
                .when(secret, Input::mask_toggle),
        )
}

pub(super) fn action_row(
    leading: Option<Div>,
    dismiss: Stateful<Div>,
    submit: Option<Stateful<Div>>,
    sending: bool,
    palette: &SagePalette,
) -> AnyElement {
    h_flex()
        .debug_selector(|| "perm-actions".into())
        .flex_shrink_0()
        .gap(px(8.0))
        .child(leading.unwrap_or_else(div).flex_1().min_w_0())
        .when(!sending, |row| row.child(dismiss).children(submit))
        .when(sending, |row| {
            row.child(render_sending_pill(
                "request-sending",
                "perm-submit-sending",
                "Sending…",
                palette,
            ))
        })
        .into_any_element()
}
