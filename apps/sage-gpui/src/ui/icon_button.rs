//! Accessible buttons: one `label` feeds both the hover tooltip and the AccessKit
//! `Role::Button` name, so screen-reader names can never drift from tooltips (`W57-P2-8`).

use gpui::{
    Div, ElementId, InteractiveElement, IntoElement, ParentElement, Role, SharedString, Stateful,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, Sizable as _};

use crate::theme::SagePalette;

/// Sets the tooltip and the accessible button name from the same label.
pub trait Labeled: Sized {
    fn labeled(self, label: impl Into<SharedString>) -> Self;
}

impl Labeled for Stateful<Div> {
    fn labeled(self, label: impl Into<SharedString>) -> Self {
        let label = label.into();
        let tip = label.clone();
        self.role(Role::Button)
            .aria_label(label)
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
    }
}

impl Labeled for Button {
    fn labeled(self, label: impl Into<SharedString>) -> Self {
        let label = label.into();
        self.accessibility_label(label.clone()).tooltip(label)
    }
}

/// `28px` square icon-only button; callers add colors, hover, and `on_click`.
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    marked_icon_button(id, icon.into(), label)
}

/// The look of [`icon_button`] with any mark in it, such as a turning ring.
pub fn marked_icon_button(
    id: impl Into<ElementId>,
    mark: impl IntoElement,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    icon_square(id, mark).labeled(label)
}

pub(crate) fn icon_square(id: impl Into<ElementId>, mark: impl IntoElement) -> Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    div()
        .debug_selector(move || selector.to_string())
        .id(id)
        .size(px(28.0))
        .flex_shrink_0()
        .rounded(px(7.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(mark)
}

/// Compact ghost `gpui-component` icon button with a paired tooltip + accessible name.
pub fn ghost_icon_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: impl Into<SharedString>,
) -> Button {
    Button::new(id)
        .xsmall()
        .ghost()
        .compact()
        .icon(icon)
        .labeled(label)
}

pub fn panel_icon_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: impl Into<SharedString>,
) -> Button {
    ghost_icon_button(id, icon, label).with_size(px(20.0))
}

pub fn quiet_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: impl Into<SharedString>,
    palette: &SagePalette,
) -> Stateful<Div> {
    let hover = palette.row_selected;
    icon_button(id, icon.into().size(px(14.0)), label)
        .text_color(palette.text_secondary)
        .hover(move |button| button.bg(hover))
}
