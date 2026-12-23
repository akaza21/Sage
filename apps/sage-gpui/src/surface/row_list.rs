use std::rc::Rc;

use gpui::{
    AnyElement, ClickEvent, Context, Div, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Render,
    ScrollStrategy, SharedString, Size, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px, size, transparent_black,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::{Icon, VirtualListScrollHandle, h_flex, v_virtual_list};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;

use super::page::page_column;
use super::thread_menu::{PageMenu, anchor_under_row, asks_for_menu};
use crate::popover::{
    BoundsCell, PopoverAnchor, PopoverDismissRegistry, anchor_from_button_bounds, bounds_tracker,
};
use crate::state::{SurfacePage, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::icon_button;

const ROWS_PER_PAGE_KEY: usize = 8;

pub(super) struct RowList {
    pub(super) focus: FocusHandle,
    menu: Option<RowMenu>,
    pub(super) menu_focus: FocusHandle,
    bounds: BoundsCell,
    scroll: VirtualListScrollHandle,
    sizes: Rc<Vec<Size<Pixels>>>,
    keys: Vec<Option<String>>,
    selected: Option<String>,
    refocus: bool,
    showing: bool,
}

struct RowMenu {
    key: String,
    anchor: PopoverAnchor,
    confirming: bool,
}

pub(super) trait ListPage: Render + Sized {
    const PAGE: SurfacePage;

    fn state(&self) -> &Entity<WorkbenchState>;
    fn list(&self) -> &RowList;
    fn list_mut(&mut self) -> &mut RowList;
    fn open(&mut self, key: &str, cx: &mut Context<Self>);
    fn render_row(&self, index: usize, window: &Window, cx: &Context<Self>) -> AnyElement;

    fn has_menu(&self, _: &str) -> bool {
        true
    }

    fn track_showing(&mut self, cx: &mut Context<Self>) -> (bool, bool) {
        let state = self.state().read(cx);
        let showing =
            state.window_mode == WorkbenchWindowMode::Surface && state.surface_page == Self::PAGE;
        let list = self.list_mut();
        let opened = !std::mem::replace(&mut list.showing, showing) && showing;
        if opened {
            list.refocus = true;
            cx.notify();
        }
        (showing, opened)
    }

    fn set_rows(
        &mut self,
        rows: impl Iterator<Item = (Option<String>, f32)>,
        cx: &mut Context<Self>,
    ) {
        let list = self.list_mut();
        let old = list.selected_index();
        let (keys, sizes): (Vec<_>, Vec<_>) = rows
            .map(|(key, height)| (key, size(px(0.0), px(height))))
            .unzip();
        (list.keys, list.sizes) = (keys, Rc::new(sizes));
        if let Some(old) = old
            && list.selected_index().is_none()
        {
            let end = list.keys.len().min(old + 1);
            list.selected = list.keys[..end].iter().rev().flatten().next().cloned();
        }
        if let Some(menu) = &list.menu
            && !list.keys.iter().flatten().any(|key| *key == menu.key)
        {
            self.close_menu(cx);
        }
        cx.notify();
    }

    fn activate(&mut self, key: &str, cx: &mut Context<Self>) {
        self.list_mut().selected = Some(key.to_owned());
        self.open(key, cx);
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let list = self.list_mut();
        if list.menu.is_some() || !list.focus.is_focused(window) {
            return;
        }
        if list.move_selection(event) {
            cx.notify();
        } else if event.keystroke.key == "enter"
            && let Some(key) = list.selected.clone()
        {
            self.activate(&key, cx);
        } else if asks_for_menu(event)
            && let Some(index) = list.selected_index()
            && let Some(key) = list.selected.clone()
            && self.has_menu(&key)
        {
            let list = self.list();
            list.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            let bottom = list.sizes[..=index].iter().map(|size| size.height).sum();
            let anchor = anchor_under_row(&list.scroll, bottom, list.sizes[index].height);
            self.toggle_menu(&key, anchor, window, cx);
        } else {
            return;
        }
        cx.stop_propagation();
    }

    fn toggle_menu(
        &mut self,
        key: &str,
        anchor: PopoverAnchor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let list = self.list_mut();
        let was_open = list.menu.as_ref().is_some_and(|menu| menu.key == key);
        list.selected = Some(key.to_owned());
        if PopoverDismissRegistry::should_open_on_toggle(&menu_id(key), was_open, window, cx) {
            list.menu = Some(RowMenu {
                key: key.to_owned(),
                anchor,
                confirming: false,
            });
            list.refocus = false;
            window.prevent_default();
            window.focus(&list.menu_focus, cx);
        } else {
            self.close_menu(cx);
        }
        cx.notify();
    }

    fn confirm_in_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let list = self.list_mut();
        if let Some(menu) = &mut list.menu {
            menu.confirming = true;
            window.focus(&list.menu_focus, cx);
            cx.notify();
        }
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let list = self.list_mut();
        let Some(menu) = list.menu.take() else {
            return false;
        };
        list.refocus = true;
        PopoverDismissRegistry::unregister(&menu_id(&menu.key), cx);
        cx.notify();
        true
    }

    fn render_menu(
        &self,
        (width, height): (f32, f32),
        content: impl FnOnce(&str, bool, &mut Context<Self>) -> Option<Div>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let list = self.list();
        let menu = list.menu.as_ref()?;
        let content = content(&menu.key, menu.confirming, cx)?;
        PageMenu {
            id: menu_id(&menu.key),
            anchor: menu.anchor,
            width,
            height,
            page: &list.bounds,
            focus: &list.menu_focus,
            close: Self::close_menu,
        }
        .render(content, window, cx)
    }

    fn row(&self, key: &str, height: f32, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let (list, palette) = (self.list(), self.state().read(cx).palette());
        let selected = list.is_selected(key);
        let focused = selected && list.focus.is_focused(window) && window.last_input_was_keyboard();
        let open = key.to_owned();
        let id = format!("surface-row-{key}");
        selectable_row(id, height, selected, focused, palette)
            .border_b_1()
            .border_color(palette.hairline)
            .pl(px(12.0))
            .pr(px(10.0))
            .gap(px(14.0))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.click_count() <= 1 {
                    this.activate(&open, cx);
                }
            }))
    }

    fn row_with_menu(
        &self,
        key: &str,
        height: f32,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let menu_key = key.to_owned();
        self.row(key, height, window, cx).on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                let at = event.position;
                let anchor = PopoverAnchor::Cursor(f32::from(at.x), f32::from(at.y));
                this.toggle_menu(&menu_key, anchor, window, cx);
            }),
        )
    }

    fn row_button(
        &self,
        key: &str,
        name: &str,
        icon: impl Into<Icon>,
        label: &'static str,
        cx: &Context<Self>,
        run: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let palette = self.state().read(cx).palette();
        let id = format!("surface-{name}-{key}");
        row_action(id, icon, label, self.list().is_selected(key), palette).on_click(cx.listener(
            move |this, event: &ClickEvent, _, cx| {
                cx.stop_propagation();
                if event.click_count() <= 1 {
                    this.list_mut().refocus = true;
                    run(this, cx);
                    cx.notify();
                }
            },
        ))
    }

    fn more_button(&self, key: &str, cx: &Context<Self>) -> Stateful<Div> {
        let palette = self.state().read(cx).palette();
        let (id, menu_key) = (format!("surface-more-{key}"), key.to_owned());
        let selected = self.list().is_selected(key);
        row_action(id, AssetIcon::Ellipsis, "More", selected, palette).on_click(cx.listener(
            move |this, event: &ClickEvent, window, cx| {
                cx.stop_propagation();
                let anchor = anchor_from_button_bounds(&BoundsCell::default(), event.position());
                this.toggle_menu(&menu_key, anchor, window, cx);
            },
        ))
    }

    fn take_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.list_mut().refocus) {
            return;
        }
        cx.defer_in(window, |this, window, cx| {
            if this.state().read(cx).overlay.is_none() {
                window.focus(&this.list().focus, cx);
            }
        });
    }

    fn render_list(
        &self,
        id: &'static str,
        menu: Option<AnyElement>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<Self> {
        let list = self.list();
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .track_focus(&list.focus)
            .tab_index(0)
            .on_key_down(cx.listener(Self::on_key_down))
            .child(bounds_tracker(list.bounds.clone()))
            .child(
                v_virtual_list(
                    cx.entity(),
                    id,
                    list.sizes.clone(),
                    |this, range, window, cx| {
                        range
                            .map(|index| page_column(this.render_row(index, window, cx)))
                            .collect()
                    },
                )
                .track_scroll(&list.scroll),
            )
            .child(Scrollbar::vertical(&list.scroll))
            .children(menu)
    }
}

fn menu_id(key: &str) -> String {
    format!("surface-pop-{key}")
}

impl RowList {
    pub(super) fn new<V>(cx: &Context<V>) -> Self {
        Self {
            focus: cx.focus_handle(),
            menu: None,
            menu_focus: cx.focus_handle(),
            bounds: BoundsCell::default(),
            scroll: VirtualListScrollHandle::new(),
            sizes: Rc::default(),
            keys: Vec::new(),
            selected: None,
            refocus: false,
            showing: false,
        }
    }

    pub(super) const fn refocus(&mut self) {
        self.refocus = true;
    }

    pub(super) fn is_selected(&self, key: &str) -> bool {
        self.selected.as_deref() == Some(key)
    }

    fn selected_index(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.keys
            .iter()
            .position(|key| key.as_ref() == Some(selected))
    }

    fn move_selection(&mut self, event: &KeyDownEvent) -> bool {
        if event.keystroke.modifiers.modified() {
            return false;
        }
        let rows: Vec<usize> = (0..self.keys.len())
            .filter(|&index| self.keys[index].is_some())
            .collect();
        let last = rows.len().saturating_sub(1);
        let current = self
            .selected_index()
            .and_then(|selected| rows.iter().position(|&index| index == selected));
        let next = match event.keystroke.key.as_str() {
            "down" => current.map_or(0, |row| row + 1),
            "up" => current.map_or(last, |row| row.saturating_sub(1)),
            "pagedown" => current.unwrap_or(0) + ROWS_PER_PAGE_KEY,
            "pageup" => current.unwrap_or(0).saturating_sub(ROWS_PER_PAGE_KEY),
            "home" => 0,
            "end" => last,
            _ => return false,
        };
        if let Some(&index) = rows.get(next.min(last)) {
            self.selected.clone_from(&self.keys[index]);
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        true
    }
}

pub(super) fn selectable_row(
    id: impl Into<SharedString>,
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
            row.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(palette.accent),
            )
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
