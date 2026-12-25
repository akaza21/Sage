use gpui::{
    App, ClickEvent, Context, Div, Hsla, IntoElement, ParentElement, Pixels, SharedString,
    Stateful, Styled, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::{IconName, Sizable as _, StyledExt as _, h_flex, input::Input, v_flex};

use super::SettingsView;
use super::ui::{
    SegmentSize, action_button, card_row, divider, linear_card, section_header, segment_pill,
    segmented_bar, setting_row, status_badge, subsection_header_with_right, switch_control,
};
use crate::theme::SagePalette;
use crate::ui::{CanDisable, copy_and_toast};

pub(super) fn page(title: &'static str, subtitle: &'static str, palette: SagePalette) -> Div {
    v_flex()
        .gap(px(24.0))
        .child(section_header(title, subtitle, palette))
}

pub(super) fn section_with_right(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    right: impl IntoElement,
    card: impl IntoElement,
    palette: SagePalette,
) -> Div {
    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(10.0))
        .child(subsection_header_with_right(
            title,
            Some(subtitle.into()),
            right,
            palette,
        ))
        .child(card)
}

pub(super) fn rows_card(rows: impl IntoIterator<Item: IntoElement>, palette: SagePalette) -> Div {
    let rows = rows.into_iter().enumerate();
    rows.fold(linear_card(palette), |card, (idx, row)| {
        card.when(idx > 0, |card| card.child(divider(palette)))
            .child(row)
    })
}

pub(super) fn switch_row(
    id: &'static str,
    title: &'static str,
    detail: &'static str,
    on: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    setting_row(
        title,
        detail,
        palette,
        switch_control(id, title, on, palette, on_click),
    )
}

pub(super) fn choice_pills<T: Clone + PartialEq + 'static>(
    choices: impl IntoIterator<Item = (impl Into<SharedString>, impl Into<SharedString>, T)>,
    chosen: &T,
    palette: SagePalette,
    cx: &Context<SettingsView>,
    choose: impl Fn(&mut SettingsView, T, &mut Window, &mut Context<SettingsView>) + Clone + 'static,
) -> Vec<Stateful<Div>> {
    choices
        .into_iter()
        .map(|(id, label, value)| {
            let choose = choose.clone();
            let active = value == *chosen;
            segment_pill(
                id,
                label,
                None,
                active,
                SegmentSize::Regular,
                palette,
                cx.listener(move |view, _, window, cx| choose(view, value.clone(), window, cx)),
            )
        })
        .collect()
}

pub(super) fn choice_row<T: Clone + PartialEq + 'static>(
    title: &'static str,
    detail: &'static str,
    choices: impl IntoIterator<Item = (impl Into<SharedString>, impl Into<SharedString>, T)>,
    chosen: &T,
    palette: SagePalette,
    cx: &Context<SettingsView>,
    choose: impl Fn(&mut SettingsView, T, &mut Window, &mut Context<SettingsView>) + Clone + 'static,
) -> Div {
    let pills = choice_pills(choices, chosen, palette, cx, choose);
    setting_row(
        title,
        detail,
        palette,
        segmented_bar(palette).children(pills),
    )
}

pub(crate) fn row_title(text: impl Into<SharedString>, palette: SagePalette) -> Div {
    div()
        .text_size(px(13.0))
        .font_medium()
        .text_color(palette.text_primary)
        .child(text.into())
}

pub(crate) fn muted_text(
    size: impl Into<Pixels>,
    text: impl Into<SharedString>,
    palette: SagePalette,
) -> Div {
    div()
        .text_size(size.into())
        .text_color(palette.text_muted)
        .child(text.into())
}

pub(super) fn note_row(text: impl Into<SharedString>, palette: SagePalette) -> Div {
    card_row().child(muted_text(px(12.5), text, palette))
}

pub(super) fn error_text(text: impl Into<SharedString>, palette: SagePalette) -> Div {
    muted_text(px(12.0), text, palette).text_color(palette.danger)
}

pub(super) fn count_badge(text: impl Into<SharedString>, palette: SagePalette) -> Div {
    status_badge(text, palette.row_selected, palette.text_secondary)
}

pub(super) fn input_well(input: Input, bg: Hsla, palette: SagePalette) -> Div {
    h_flex()
        .h(px(30.0))
        .px(px(9.0))
        .items_center()
        .rounded(px(7.0))
        .bg(bg)
        .border_1()
        .border_color(palette.hairline_strong)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.5))
                .child(input.small().appearance(false).bordered(false)),
        )
}

pub(super) fn copy_button(
    id: String,
    label: &'static str,
    text: String,
    told: &'static str,
    palette: SagePalette,
    cx: &Context<SettingsView>,
) -> CanDisable {
    let copy = cx.listener(move |view, _, _, cx| {
        copy_and_toast(&view.state, text.clone(), told, cx);
    });
    action_button(id, label, IconName::Copy, false, palette, copy)
}
