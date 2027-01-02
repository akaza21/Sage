use std::sync::{Arc, LazyLock};

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FontFeatures, Hsla, InteractiveElement as _,
    IntoElement, ParentElement, SharedString, Stateful, StatefulInteractiveElement as _, Styled,
    Window, div, prelude::FluentBuilder, px,
};
use gpui_component::{IconName, Sizable as _, StyledExt as _, h_flex, input::Input, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_workbench_store::{
    DEFAULT_UI_ZOOM_PCT, MAX_UI_ZOOM_PCT, MIN_UI_ZOOM_PCT, step_ui_zoom_pct,
};

use super::SettingsView;
use super::ui::{
    SegmentSize, action_button, card_row, card_section, divider, linear_card, section_header,
    segment_pill, segmented_bar, setting_row, status_badge, subsection_header_with_right,
    subtle_action_button, switch_control,
};
pub(crate) use super::ui_metrics::{muted_text, row_title};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{
    CanDisable, KeyboardStop as _, Labeled as _, Named as _, ReadAsDisabled as _, confirm_buttons,
    copy_and_toast, tinted_icon,
};

pub(super) fn page(title: &'static str, subtitle: &'static str, palette: SagePalette) -> Div {
    v_flex()
        .gap(px(24.0))
        .child(section_header(title, subtitle, palette))
}

pub(super) fn section_with_right(
    title: impl IntoElement,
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

pub(super) fn rows_section(
    title: impl IntoElement,
    subtitle: impl Into<Option<&'static str>>,
    rows: impl IntoIterator<Item: IntoElement>,
    palette: SagePalette,
) -> Div {
    card_section(title, subtitle.into(), rows_card(rows, palette), palette)
}

pub(super) fn split_row(left: impl IntoElement, right: impl IntoElement) -> Div {
    h_flex()
        .flex_wrap()
        .justify_between()
        .gap_2()
        .child(left)
        .child(right)
}

pub(super) fn buttons(buttons: impl IntoIterator<Item: IntoElement>) -> Div {
    h_flex()
        .flex_wrap()
        .flex_shrink_0()
        .gap(px(6.0))
        .children(buttons)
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

pub(super) fn wrapped_pills(pills: Vec<Stateful<Div>>) -> Div {
    h_flex().flex_wrap().gap(px(4.0)).children(pills)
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

pub(super) fn title_and_detail(title: impl IntoElement, detail: Div, palette: SagePalette) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(2.0))
        .child(row_title(title, palette).truncate())
        .child(detail)
}

pub(super) fn item_row(text: Div, buttons: Div) -> Div {
    h_flex()
        .w_full()
        .px(px(16.0))
        .py(px(11.0))
        .justify_between()
        .gap_3()
        .child(text)
        .child(buttons.flex_shrink_0().gap(px(6.0)))
}

pub(super) fn delete_button<D>(
    view: &SettingsView,
    id: String,
    (label, confirm_label): (&'static str, String),
    busy: bool,
    palette: SagePalette,
    cx: &Context<SettingsView>,
    delete: D,
) -> AnyElement
where
    D: Fn(&mut SettingsView, &mut Context<SettingsView>) + 'static,
{
    if view.confirming.as_ref() != Some(&id) {
        let asking = id.clone();
        let ask = cx.listener(move |view, _, _, cx| {
            view.confirming = Some(asking.clone());
            cx.notify();
        });
        return action_button(id, label, AssetIcon::Trash, busy, palette, ask).into_any_element();
    }
    let answer = |delete: Option<D>| {
        let view = cx.weak_entity();
        move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |view, cx| {
                view.confirming = None;
                if let Some(delete) = delete.as_ref().filter(|_| !busy) {
                    delete(view, cx);
                }
                cx.notify();
            });
        }
    };
    let (keep, delete) = (answer(None), answer(Some(delete)));
    confirm_buttons(&id, confirm_label, palette, None, keep, delete).into_any_element()
}

pub(super) fn note_row(text: impl IntoElement, palette: SagePalette) -> Div {
    card_row().child(muted_text(px(12.5), text, palette))
}

pub(super) fn error_text(text: impl IntoElement, palette: SagePalette) -> Div {
    muted_text(px(12.0), text, palette).text_color(palette.danger)
}

pub(super) fn count_badge(text: impl IntoElement, palette: SagePalette) -> Div {
    status_badge(text, palette.row_selected, palette.text_secondary)
}

pub(super) fn input_well(input: Input, bg: Hsla, palette: SagePalette) -> Div {
    h_flex()
        .h(px(30.0))
        .px(px(9.0))
        .rounded(px(7.0))
        .bg(bg)
        .border_1()
        .border_color(palette.hairline_strong)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(ui_px(12.5))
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

pub(super) fn drawer_title(text: impl IntoElement, palette: SagePalette) -> Div {
    muted_text(px(12.5), text, palette)
        .font_medium()
        .text_color(palette.text_primary)
}

fn tabular_nums() -> FontFeatures {
    static TNUM: LazyLock<Arc<Vec<(String, u32)>>> =
        LazyLock::new(|| Arc::new(vec![("tnum".to_owned(), 1)]));
    FontFeatures(TNUM.clone())
}

pub(super) fn zoom_scale_row(
    zoom_pct: u16,
    palette: SagePalette,
    cx: &Context<SettingsView>,
) -> Div {
    let step_button =
        |id: &'static str, icon: IconName, label: &'static str, enabled: bool, delta: i16| {
            let fg = if enabled {
                palette.text_primary
            } else {
                palette.text_disabled
            };
            div()
                .named(id)
                .labeled(label)
                .size(px(25.0))
                .flex_shrink_0()
                .rounded(px(5.0))
                .flex()
                .items_center()
                .justify_center()
                .when(enabled, |el| {
                    el.cursor_pointer()
                        .keyboard_stop(&palette)
                        .hover(move |s| s.bg(palette.row_hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.mutate_appearance(window, cx, |app| {
                                app.zoom_pct = step_ui_zoom_pct(app.zoom_pct, delta);
                            });
                        }))
                })
                .when(!enabled, |el| el.cursor_default())
                .child(tinted_icon(icon, 13.0, fg))
                .read_as_disabled(!enabled)
        };
    let can_out = zoom_pct > MIN_UI_ZOOM_PCT;
    let can_in = zoom_pct < MAX_UI_ZOOM_PCT;
    let value_label = format!("{zoom_pct}%");
    let value_pill = h_flex()
        .named("ui-zoom-value")
        .min_w(px(48.0))
        .h(px(25.0))
        .px(px(8.0))
        .items_center()
        .justify_center()
        .rounded(px(5.0))
        .bg(palette.row_selected)
        .text_size(ui_px(12.0))
        .font_medium()
        .font_features(tabular_nums())
        .text_color(palette.text_primary)
        .whitespace_nowrap()
        .aria_label(format!("Interface zoom {value_label}"))
        .child(
            div()
                .debug_selector(move || format!("ui-zoom-value-{zoom_pct}"))
                .child(value_label),
        );
    let stepper = segmented_bar(palette)
        .child(step_button(
            "ui-zoom-out",
            IconName::Minus,
            "Zoom out",
            can_out,
            -1,
        ))
        .child(value_pill)
        .child(step_button(
            "ui-zoom-in",
            IconName::Plus,
            "Zoom in",
            can_in,
            1,
        ));
    let controls = h_flex()
        .items_center()
        .flex_wrap()
        .gap(px(6.0))
        .child(stepper)
        .when(zoom_pct != DEFAULT_UI_ZOOM_PCT, |row| {
            row.child(subtle_action_button(
                "ui-zoom-reset",
                "Reset",
                palette,
                cx.listener(|this, _, window, cx| {
                    this.mutate_appearance(window, cx, |app| {
                        app.zoom_pct = DEFAULT_UI_ZOOM_PCT;
                    });
                }),
            ))
        });
    setting_row(
        "Interface Zoom",
        "Scale the entire Sage interface (Ctrl/Cmd + / − / 0).",
        palette,
        controls,
    )
}
