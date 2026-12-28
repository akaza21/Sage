use gpui::{
    Div, FocusHandle, InteractiveElement as _, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, h_flex};

use crate::theme::SagePalette;
use crate::ui::{KeyboardStop as _, Named as _, icon_button, keyboard_ring};

pub(super) fn selectable_list(
    focus: &FocusHandle,
    name: &'static str,
    ring: bool,
    palette: SagePalette,
) -> Stateful<Div> {
    div()
        .id("surface-rows")
        .role(Role::ListBox)
        .aria_label(name)
        .track_focus(focus)
        .when(ring, |list| {
            list.focus_visible(move |style| keyboard_ring(style, &palette))
        })
}

pub(super) fn selectable_row(
    id: impl Into<SharedString>,
    name: impl Into<SharedString>,
    height: f32,
    selected: bool,
    focused: bool,
    palette: SagePalette,
) -> Stateful<Div> {
    let id = id.into();
    h_flex()
        .named(id.clone())
        .group(id)
        .role(Role::ListBoxOption)
        .aria_label(name)
        .aria_selected(selected)
        .relative()
        .w_full()
        .h(px(height))
        .items_center()
        .cursor_pointer()
        .rounded(px(8.0))
        .when(selected, |row| row.bg(palette.row_selected))
        .when(!selected, |row| {
            row.hover(move |style| style.bg(palette.row_hover))
        })
        .when(focused, |row| {
            let ring = div().absolute().inset_0().rounded(px(8.0));
            row.aria_active_descendant()
                .child(ring.border_1().border_color(palette.accent))
        })
}

pub(super) fn row_action(
    id: String,
    icon: impl Into<Icon>,
    label: &'static str,
    tab_stop: bool,
    palette: SagePalette,
) -> Stateful<Div> {
    let button = icon_button(SharedString::from(id), icon.into().size(px(15.0)), label);
    row_action_look(button, tab_stop, palette)
}

pub(super) fn row_action_look(
    button: Stateful<Div>,
    tab_stop: bool,
    palette: SagePalette,
) -> Stateful<Div> {
    button
        .text_color(palette.text_secondary)
        .keyboard_outline(&palette)
        .hover(move |style| style.bg(palette.fill_soft))
        .when(tab_stop, |button| button.tab_index(0))
}
