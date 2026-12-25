use gpui::{
    App, ClickEvent, Context, Div, Entity, FocusHandle, Hsla, InteractiveElement as _,
    KeyDownEvent, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Toggled, Window, div,
    prelude::FluentBuilder as _, px, transparent_black,
};
use gpui_component::{Icon, IconName, h_flex};

use crate::popover::{popover_menu_row_shell, popover_surface};
use crate::theme::SagePalette;

use super::can_disable::{CanDisable, ReadAsDisabled as _};

#[derive(Clone)]
pub struct MenuRow {
    id: SharedString,
    label: SharedString,
    icon: Option<Icon>,
    color: Option<Hsla>,
    shortcut: Option<SharedString>,
    checked: Option<bool>,
    submenu: bool,
    disabled: bool,
}

impl gpui::prelude::FluentBuilder for MenuRow {}

impl MenuRow {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            color: None,
            shortcut: None,
            checked: None,
            submenu: false,
            disabled: false,
        }
    }

    pub fn icon(mut self, icon: impl Into<Icon>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub const fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    pub fn shortcut(mut self, keys: impl Into<SharedString>) -> Self {
        self.shortcut = Some(keys.into());
        self
    }

    pub const fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    pub const fn submenu(mut self, submenu: bool) -> Self {
        self.submenu = submenu;
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(super) const fn is_disabled(&self) -> bool {
        self.disabled
    }

    pub(super) fn text_length(&self) -> usize {
        let keys = self.shortcut.as_ref().map_or(0, |it| it.chars().count());
        self.label.chars().count() + keys
    }

    pub fn build(self, palette: &SagePalette) -> CanDisable {
        let base = if self.disabled {
            h_flex()
                .id(self.id.clone())
                .h(px(30.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
        } else {
            popover_menu_row_shell(self.id.clone(), palette)
        };
        let label_color = self.label_color(palette);
        let icon_color = self.icon_color(palette);
        self.describe(base)
            .when_some(self.icon, |row, icon| {
                row.child(icon.size(px(13.0)).text_color(icon_color))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.5))
                    .text_color(label_color)
                    .child(self.label),
            )
            .when_some(self.shortcut, |row, keys| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .text_color(palette.text_muted)
                        .child(keys),
                )
            })
            .when(self.checked == Some(true), |row| {
                row.child(
                    Icon::new(IconName::Check)
                        .size(px(13.0))
                        .text_color(palette.accent),
                )
            })
            .when(self.submenu, |row| {
                row.child(
                    Icon::new(IconName::ChevronRight)
                        .size(px(13.0))
                        .text_color(palette.text_muted),
                )
            })
            .read_as_disabled(self.disabled)
    }

    pub fn on_pick<V: 'static>(
        self,
        palette: &SagePalette,
        view: &Entity<V>,
        run: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> CanDisable {
        self.build(palette).on_click(picks(view, run))
    }

    pub fn build_focusable(self, order: usize, palette: &SagePalette) -> CanDisable {
        let accent = palette.accent;
        self.build(palette)
            .tab_index(order as isize)
            .border_1()
            .border_color(transparent_black())
            .focus_visible(move |style| style.border_color(accent))
    }

    pub fn build_compact(self, palette: &SagePalette) -> CanDisable {
        let label_color = self.label_color(palette);
        let icon_color = self.icon_color(palette);
        let hover = palette.row_pressed;
        let is_checked = self.checked == Some(true);
        let check = is_checked.then(|| Icon::new(IconName::Check));
        let keys_color = if self.disabled {
            palette.text_disabled
        } else {
            palette.text_muted
        };
        let base = h_flex()
            .id(self.id.clone())
            .h(px(24.0))
            .pr(px(10.0))
            .items_center()
            .rounded(px(6.0))
            .when(!self.disabled, |row| {
                row.cursor_pointer().hover(move |s| s.bg(hover))
            });
        self.describe(base)
            .child(
                h_flex()
                    .w(px(26.0))
                    .flex_shrink_0()
                    .justify_center()
                    .when_some(self.icon.or(check), |slot, icon| {
                        slot.child(icon.size(px(13.0)).text_color(icon_color))
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.0))
                    .text_color(label_color)
                    .child(self.label),
            )
            .when_some(self.shortcut, |row, keys| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .pl(px(32.0))
                        .text_size(px(12.0))
                        .text_color(keys_color)
                        .child(keys),
                )
            })
            .when(self.submenu, |row| {
                row.child(
                    Icon::new(IconName::ChevronRight)
                        .size(px(14.0))
                        .text_color(label_color),
                )
            })
            .read_as_disabled(self.disabled)
    }

    fn label_color(&self, palette: &SagePalette) -> Hsla {
        if self.disabled {
            palette.text_disabled
        } else {
            self.color.unwrap_or(palette.text_body)
        }
    }

    fn icon_color(&self, palette: &SagePalette) -> Hsla {
        if self.disabled {
            palette.text_disabled
        } else {
            self.color.unwrap_or(palette.text_secondary)
        }
    }

    fn describe(&self, row: Stateful<Div>) -> Stateful<Div> {
        let selector = self.id.clone();
        row.debug_selector(move || selector.to_string())
            .role(if self.checked.is_some() {
                Role::MenuItemCheckBox
            } else {
                Role::MenuItem
            })
            .aria_label(self.label.clone())
            .when_some(self.shortcut.clone(), |row, keys| {
                row.aria_keyshortcuts(keys)
            })
            .when_some(self.checked, |row, on| row.aria_toggled(Toggled::from(on)))
    }
}

pub fn picks<V: 'static>(
    view: &Entity<V>,
    run: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let view = view.clone();
    move |_, window, cx| view.update(cx, |view, cx| run(view, window, cx))
}

pub fn context_menu_surface(palette: &SagePalette) -> Div {
    popover_surface(palette)
        .min_w(px(200.0))
        .p(px(4.0))
        .rounded(px(8.0))
}

pub fn menu_separator(palette: &SagePalette) -> Div {
    div()
        .h(px(1.0))
        .mx(px(6.0))
        .my(px(4.0))
        .flex_shrink_0()
        .bg(palette.hairline)
}

pub fn context_menu_separator(palette: &SagePalette) -> Div {
    menu_separator(palette)
        .mx(px(-4.0))
        .my(px(5.0))
        .bg(palette.hairline_strong)
}

pub fn menu_caption(text: impl Into<SharedString>, palette: &SagePalette) -> Div {
    div()
        .px(px(8.0))
        .py(px(3.0))
        .truncate()
        .text_size(px(11.0))
        .text_color(palette.text_muted)
        .child(text.into())
}

fn step_menu_focus(menu: &FocusHandle, event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    let before = window.focused(cx);
    let key = event.keystroke.key.as_str();
    if matches!(key, "home" | "end") {
        window.focus(menu, cx);
    }
    match key {
        "down" | "home" => window.focus_next(cx),
        "up" | "end" if menu.is_focused(window) => focus_last_row(menu, window, cx),
        "up" => window.focus_prev(cx),
        _ => return,
    }
    cx.stop_propagation();
    if let Some(before) = before.filter(|_| !menu.contains_focused(window, cx)) {
        window.focus(&before, cx);
    }
}

fn focus_last_row(menu: &FocusHandle, window: &mut Window, cx: &mut App) {
    window.focus_next(cx);
    let first = window.focused(cx);
    let mut last = first.clone();
    while menu.contains_focused(window, cx) {
        last = window.focused(cx);
        window.focus_next(cx);
        if window.focused(cx) == first {
            break;
        }
    }
    if let Some(last) = last {
        window.focus(&last, cx);
    }
}

pub(crate) fn with_menu_keys(menu: Div, focus: &FocusHandle) -> Div {
    let keys = focus.clone();
    menu.track_focus(focus)
        .tab_group()
        .on_key_down(move |event, window, cx| step_menu_focus(&keys, event, window, cx))
}
