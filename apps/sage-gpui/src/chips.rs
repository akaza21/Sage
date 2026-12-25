//! Shared toggleable filter chip used by sidebar filter popovers, Settings, and Artifacts (`V4`).

use gpui::{
    AnyElement, App, ClickEvent, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex};

use crate::theme::SagePalette;
use crate::ui::KeyboardStop as _;

/// Shared toggleable filter chip (`V4`).
pub fn filter_chip(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    selected: bool,
    compact: bool,
    palette: &SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (id, label, p) = (id.into(), label.into(), *palette);
    let dbg = id.to_string();
    h_flex()
        .id(id)
        .debug_selector(move || dbg.clone())
        .when(!compact, |d| {
            d.flex_1()
                .min_w_0()
                .h(px(26.0))
                .px(px(8.0))
                .gap(px(5.0))
                .rounded(px(7.0))
                .text_size(px(11.5))
        })
        .when(compact, |d| {
            d.h(px(22.0))
                .px(px(7.0))
                .rounded(px(6.0))
                .text_size(px(11.0))
        })
        .items_center()
        .border_1()
        .cursor_pointer()
        .font_weight(FontWeight::MEDIUM)
        .when(selected && compact, |d| {
            d.bg(p.accent_surface)
                .border_color(p.accent)
                .text_color(p.accent_text)
        })
        .when(selected && !compact, |d| {
            d.bg(p.row_selected)
                .border_color(p.hairline_strong)
                .text_color(p.text_primary)
        })
        .when(!selected, |d| {
            d.bg(if compact { p.card } else { p.composer })
                .border_color(p.hairline)
                .text_color(p.text_secondary)
                .hover(move |s| s.bg(p.row_hover).text_color(p.text_primary))
        })
        .button_stop(label.clone(), palette)
        .on_click(on_click)
        .when(selected && !compact, |d| {
            d.child(
                Icon::new(IconName::Check)
                    .size(px(11.0))
                    .text_color(p.accent),
            )
        })
        .child(
            div()
                .when(!compact, |d| d.flex_1().min_w_0().truncate())
                .child(label),
        )
        .into_any_element()
}
