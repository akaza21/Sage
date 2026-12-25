use gpui::{
    Div, FocusHandle, InteractiveElement as _, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
    transparent_black,
};
use gpui_component::{Icon, h_flex};

use crate::theme::SagePalette;
use crate::ui::{icon_button, keyboard_ring};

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
    let selector = id.clone();
    h_flex()
        .id(id.clone())
        .debug_selector(move || selector.to_string())
        .group(id)
        .role(Role::ListBoxOption)
        .aria_label(name)
        .aria_selected(selected)
        .relative()
        .w_full()
        .h(px(height))
        .items_center()
        .cursor_pointer()
        .hover(move |style| style.bg(palette.row_hover).rounded(px(8.0)))
        .when(selected, |row| {
            row.bg(palette.row_selected).rounded(px(8.0))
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
    let id = SharedString::from(id);
    let selector = id.clone();
    icon_button(id, icon.into().size(px(15.0)), label)
        .text_color(palette.text_secondary)
        .debug_selector(move || selector.to_string())
        .border_1()
        .border_color(transparent_black())
        .hover(move |style| style.bg(palette.fill_soft))
        .when(tab_stop, |button| button.tab_index(0))
        .focus_visible(move |style| style.border_color(palette.accent))
}
