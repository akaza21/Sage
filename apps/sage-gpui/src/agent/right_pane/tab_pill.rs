//! The frame and the small buttons that every tab of the Agent right pane shares.

use gpui::{
    App, ClickEvent, Div, FocusHandle, InteractiveElement as _, ParentElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, prelude::*,
    px,
};
use gpui_component::{Icon, IconName, h_flex};

use crate::theme::SagePalette;
use crate::ui::{KeyboardStop as _, Labeled as _, tinted_icon};

const EDGE: f32 = 7.0;
pub(super) const BESIDE_CLOSE: f32 = EDGE + 16.0;
const MIN_WIDTH: f32 = 56.0;
const ROOM_FOR_A_BUTTON: f32 = 24.0;
const ROOM_BESIDE_BUTTONS: f32 = 28.0;

pub(super) fn tab_pill_shell(
    tag: &str,
    label: &str,
    active: Option<&FocusHandle>,
    standing_buttons: usize,
    p: &SagePalette,
) -> Stateful<Div> {
    let selector = tag.to_owned();
    let min_width = match standing_buttons {
        0 => MIN_WIDTH,
        count => MIN_WIDTH + ROOM_BESIDE_BUTTONS + ROOM_FOR_A_BUTTON * count as f32,
    };
    h_flex()
        .id(SharedString::from(tag.to_owned()))
        .debug_selector(move || selector.clone())
        .group(group_of(tag))
        .relative()
        .h(px(28.0))
        .flex_1()
        .min_w(px(min_width))
        .max_w(px(164.0))
        .overflow_hidden()
        .rounded(px(7.0))
        .px(px(EDGE))
        .gap(px(5.0))
        .cursor_pointer()
        .role(Role::Tab)
        .aria_label(label.to_owned())
        .aria_selected(active.is_some())
        .keyboard_stop(p)
        .map(|tab| match active {
            Some(focus) => tab.track_focus(focus).bg(p.row_selected),
            None => tab.hover(|h| h.bg(p.row_hover)),
        })
}

fn group_of(tag: &str) -> SharedString {
    format!("grp-{tag}").into()
}

/// A small button in the tab `tag`. With `hidden_at`, it appears that far from the right edge,
/// over the title, while the pointer is over the tab.
pub(super) fn tab_button(
    tag: &str,
    part: &str,
    tip: &'static str,
    hidden_at: Option<f32>,
    icon: Icon,
    p: &SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let selector = format!("{tag}-{part}");
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .size(px(16.0))
        .rounded(px(4.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .flex_shrink_0()
        .hover(|h| h.bg(p.card.blend(p.fill_soft)))
        .when_some(hidden_at, |d, right| {
            d.absolute()
                .right(px(right))
                .bg(p.card.blend(p.row_selected))
                .invisible()
                .group_hover(group_of(tag), |s| s.visible())
        })
        .labeled(tip)
        .keyboard_stop(p)
        .on_click(move |event, window, cx| {
            cx.stop_propagation();
            on_click(event, window, cx);
        })
        .child(icon)
}

pub(super) fn tab_close_button(
    tag: &str,
    is_shown: bool,
    p: &SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let icon = tinted_icon(IconName::Close, 10.0, p.text_muted);
    let hidden_at = (!is_shown).then_some(EDGE);
    tab_button(tag, "x", "Close tab", hidden_at, icon, p, on_click)
}
