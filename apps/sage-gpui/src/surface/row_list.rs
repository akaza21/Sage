use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, ClickEvent, Context, Div, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Render,
    ScrollStrategy, SharedString, Size, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, point, px, size,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::{Icon, VirtualListScrollHandle, v_virtual_list};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;

use super::page::page_column;
use super::page_menu::{PageMenu, anchor_under_row, asks_for_menu};
use super::row_parts::{row_action, selectable_list, selectable_row};
use crate::popover::{
    BoundsCell, PopoverAnchor, PopoverDismissRegistry, anchor_from_button_bounds,
};
use crate::state::{SurfacePage, WorkbenchState};

const ROWS_PER_PAGE_KEY: usize = 8;

pub(super) struct RowList {
    pub(super) focus: FocusHandle,
    pub(super) menu: Option<RowMenu>,
    pub(super) menu_focus: FocusHandle,
    pub(super) scroll: VirtualListScrollHandle,
    pub(super) sizes: Rc<Vec<Size<Pixels>>>,
    keys: Vec<Option<String>>,
    pub(super) selected: Option<String>,
    pub(super) last_index: usize,
    refocus: bool,
    showing: bool,
}

pub(super) struct RowMenu {
    pub(super) key: String,
    pub(super) anchor: Option<PopoverAnchor>,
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

    fn place_row(row: AnyElement) -> AnyElement {
        page_column(row).into_any_element()
    }

    fn rows_drawn(&mut self, _: Range<usize>, _: &mut Context<Self>) {}

    fn is_typing(&self, _: &Window, _: &Context<Self>) -> bool {
        false
    }

    fn anchor_of(&self, index: usize, _: &mut Context<Self>) -> Option<PopoverAnchor> {
        let list = self.list();
        list.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        Some(list.anchor_under(index))
    }

    fn take_keyboard(&mut self, cx: &mut Context<Self>) {
        self.list_mut().refocus = true;
        cx.notify();
    }

    fn track_showing(&mut self, cx: &mut Context<Self>) -> (bool, bool) {
        let state = self.state().read(cx);
        let showing =
            state.window_mode == WorkbenchWindowMode::Surface && state.surface_page == Self::PAGE;
        let opened = !std::mem::replace(&mut self.list_mut().showing, showing) && showing;
        if opened {
            self.take_keyboard(cx);
        }
        (showing, opened)
    }

    fn set_rows(
        &mut self,
        rows: impl Iterator<Item = (Option<String>, f32)>,
        cx: &mut Context<Self>,
    ) {
        let list = self.list_mut();
        list.last_index = list.selected_index().unwrap_or(list.last_index);
        let (keys, sizes): (Vec<_>, Vec<_>) = rows
            .map(|(key, height)| (key, size(px(0.0), px(height))))
            .unzip();
        let old = std::mem::replace(&mut list.keys, keys);
        list.sizes = Rc::new(sizes);
        list.select_neighbor();
        if let Some(menu) = &list.menu
            && list.index_of(&menu.key).is_none()
            && old.iter().flatten().any(|key| *key == menu.key)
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
        if list.menu.is_some() || !list.focus.contains_focused(window, cx) {
            return;
        }
        if let Some(index) = list.target_of(event, ROWS_PER_PAGE_KEY) {
            list.selected.clone_from(&list.keys[index]);
            list.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            window.focus(&list.focus, cx);
            cx.notify();
        } else if !list.focus.is_focused(window) {
            return;
        } else if event.keystroke.key == "enter"
            && let Some(key) = list.selected.clone()
        {
            self.activate(&key, cx);
        } else if !asks_for_menu(event) || !self.open_selected_menu(window, cx) {
            return;
        }
        cx.stop_propagation();
    }

    fn open_selected_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let list = self.list();
        if list.menu.is_none()
            && list.focus.is_focused(window)
            && let Some(index) = list.selected_index()
            && let Some(key) = list.selected.clone()
            && self.has_menu(&key)
            && let Some(anchor) = self.anchor_of(index, cx)
        {
            self.toggle_menu(&key, Some(anchor), window, cx);
            return true;
        }
        false
    }

    fn toggle_menu(
        &mut self,
        key: &str,
        anchor: Option<PopoverAnchor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let list = self.list_mut();
        let was_open = list.shows_menu(key);
        if PopoverDismissRegistry::should_open_on_toggle(&menu_id(key), was_open, window, cx) {
            if list.index_of(key).is_some() {
                list.selected = Some(key.to_owned());
            }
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
        width: f32,
        content: impl FnOnce(&str, bool, &mut Context<Self>) -> Option<Div>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let list = self.list();
        let menu = list.menu.as_ref()?;
        let content = content(&menu.key, menu.confirming, cx)?;
        let menu = PageMenu {
            id: menu_id(&menu.key),
            anchor: menu.anchor?,
            width,
            focus: &list.menu_focus,
            close: Self::close_menu,
        };
        Some(menu.render(content, window, cx))
    }

    fn row(
        &self,
        key: &str,
        name: SharedString,
        height: f32,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (list, palette) = (self.list(), self.state().read(cx).palette());
        let (selected, focused) = list.highlight_of(key, window);
        let open = key.to_owned();
        let id = format!("surface-row-{key}");
        selectable_row(id, name, height, selected, focused, palette)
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
        name: SharedString,
        height: f32,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        Self::with_menu(self.row(key, name, height, window, cx), key, cx)
    }

    fn with_menu(row: Stateful<Div>, key: &str, cx: &Context<Self>) -> Stateful<Div> {
        let key = key.to_owned();
        row.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                let at = event.position;
                let anchor = PopoverAnchor::Cursor(f32::from(at.x), f32::from(at.y));
                this.toggle_menu(&key, Some(anchor), window, cx);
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
                this.toggle_menu(&menu_key, Some(anchor), window, cx);
            },
        ))
    }

    fn take_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.list_mut().refocus) {
            return;
        }
        cx.defer_in(window, |this, window, cx| {
            if this.state().read(cx).overlay.is_none() && !this.is_typing(window, cx) {
                window.focus(&this.list().focus, cx);
            }
        });
    }

    fn render_list(
        &self,
        id: &'static str,
        name: &'static str,
        menu: Option<AnyElement>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<Self> {
        let list = self.list();
        let palette = self.state().read(cx).palette();
        let ring = list.selected_index().is_none() && !list.keys.is_empty();
        selectable_list(&list.focus, name, ring, palette)
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                v_virtual_list(
                    cx.entity(),
                    id,
                    list.sizes.clone(),
                    |this, range, window, cx| {
                        let rows = range.clone();
                        let rows = rows
                            .map(|index| Self::place_row(this.render_row(index, window, cx)))
                            .collect();
                        this.rows_drawn(range, cx);
                        rows
                    },
                )
                .track_scroll(&list.scroll),
            )
            .child(Scrollbar::vertical(&list.scroll))
            .children(menu)
    }
}

pub(super) fn menu_id(key: &str) -> String {
    format!("surface-pop-{key}")
}

impl RowList {
    pub(super) fn new<V>(cx: &Context<V>) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            menu: None,
            menu_focus: cx.focus_handle(),
            scroll: VirtualListScrollHandle::new(),
            sizes: Rc::default(),
            keys: Vec::new(),
            selected: None,
            last_index: 0,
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

    pub(super) fn highlight_of(&self, key: &str, window: &Window) -> (bool, bool) {
        let selected = self.is_selected(key);
        let focused = selected && self.focus.is_focused(window) && window.last_input_was_keyboard();
        (selected, focused)
    }

    pub(super) fn shows_menu(&self, key: &str) -> bool {
        self.menu.as_ref().is_some_and(|menu| menu.key == key)
    }

    pub(super) fn index_of(&self, key: &str) -> Option<usize> {
        self.keys
            .iter()
            .position(|each| each.as_deref() == Some(key))
    }

    pub(super) fn selected_index(&self) -> Option<usize> {
        self.index_of(self.selected.as_deref()?)
    }

    pub(super) fn select_neighbor(&mut self) {
        if self.selected.is_some() && self.selected_index().is_none() {
            let end = self.keys.len().min(self.last_index + 1);
            self.selected = self.keys[..end].iter().rev().flatten().next().cloned();
        }
    }

    fn top_of(&self, index: usize) -> Pixels {
        self.sizes[..index].iter().map(|size| size.height).sum()
    }

    pub(super) fn anchor_under(&self, index: usize) -> PopoverAnchor {
        let height = self.sizes[index].height;
        anchor_under_row(&self.scroll, self.top_of(index) + height, height)
    }

    pub(super) fn first_shown(&self) -> Option<(String, Pixels)> {
        let scrolled = -self.scroll.offset().y;
        let mut top = px(0.0);
        let index = self.sizes.iter().position(|size| {
            top += size.height;
            top > scrolled
        })?;
        let hidden = scrolled - self.top_of(index);
        (scrolled > px(0.0)).then_some((self.keys[index].clone()?, hidden))
    }

    pub(super) fn scroll_back_to(&self, first: Option<(String, Pixels)>) {
        if let Some((key, hidden)) = first
            && let Some(index) = self.index_of(&key)
        {
            let top = self.top_of(index) + hidden;
            self.scroll.set_offset(point(px(0.0), -top));
        }
    }

    pub(super) fn target_of(&self, event: &KeyDownEvent, page: usize) -> Option<usize> {
        if event.keystroke.modifiers.modified() {
            return None;
        }
        let rows: Vec<usize> = (0..self.keys.len())
            .filter(|&index| self.keys[index].is_some())
            .collect();
        let last = rows.len().checked_sub(1)?;
        let current = self
            .selected_index()
            .and_then(|selected| rows.iter().position(|&index| index == selected));
        let next = match event.keystroke.key.as_str() {
            "down" => current.map_or(0, |row| row + 1),
            "up" => current.map_or(last, |row| row.saturating_sub(1)),
            "pagedown" => current.unwrap_or(0) + page,
            "pageup" => current.unwrap_or(0).saturating_sub(page),
            "home" => 0,
            "end" => last,
            _ => return None,
        };
        Some(rows[next.min(last)])
    }
}
