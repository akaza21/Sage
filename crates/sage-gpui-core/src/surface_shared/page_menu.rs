use gpui::{AnyElement, App, Bounds, Context, Div, FocusHandle, IntoElement as _, Pixels, Window};
use gpui_component::VirtualListScrollHandle;

use crate::popover::{PopoverAnchor, render_popover_at};
use crate::ui::with_menu_keys;

pub struct RowMenu {
    pub key: String,
    pub anchor: Option<PopoverAnchor>,
    pub confirming: bool,
}

pub fn menu_id(key: &str) -> String {
    format!("surface-pop-{key}")
}

pub fn anchor_under_row(
    scroll: &VirtualListScrollHandle,
    bottom: Pixels,
    height: Pixels,
) -> PopoverAnchor {
    let view = scroll.bounds();
    anchor_in_view(view, view.top() + scroll.offset().y + bottom, height)
}

pub fn anchor_in_view(view: Bounds<Pixels>, bottom: Pixels, height: Pixels) -> PopoverAnchor {
    let y = bottom.max(view.top() + height).min(view.bottom());
    PopoverAnchor::Cursor(f32::from(view.center().x), f32::from(y))
}

pub struct PageMenu<'a, V> {
    pub id: String,
    pub anchor: PopoverAnchor,
    pub width: f32,
    pub focus: &'a FocusHandle,
    pub close: fn(&mut V, &mut Context<V>) -> bool,
}

impl<V: 'static> PageMenu<'_, V> {
    pub fn render(self, content: Div, window: &Window, cx: &mut Context<V>) -> AnyElement {
        let (view, close) = (cx.weak_entity(), self.close);
        render_popover_at(
            self.id,
            self.anchor,
            (self.width, 4.0),
            with_menu_keys(content, self.focus).into_any_element(),
            move |cx: &mut App| view.update(cx, close).unwrap_or(false),
            window,
            cx,
        )
    }
}
