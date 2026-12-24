use gpui::{
    AnyElement, App, Bounds, Context, Div, FocusHandle, InteractiveElement as _, IntoElement as _,
    KeyDownEvent, Pixels, Stateful, StatefulInteractiveElement as _, Window,
};
use gpui_component::VirtualListScrollHandle;

use crate::popover::{PopoverAnchor, render_popover_at};
use crate::theme::SagePalette;
use crate::ui::MenuRow;

pub(super) fn asks_for_menu(event: &KeyDownEvent) -> bool {
    let pressed = &event.keystroke;
    pressed.key == "menu" || (pressed.key == "f10" && pressed.modifiers.shift)
}

pub(super) fn anchor_under_row(
    scroll: &VirtualListScrollHandle,
    bottom: Pixels,
    height: Pixels,
) -> PopoverAnchor {
    let view = scroll.bounds();
    anchor_in_view(view, view.top() + scroll.offset().y + bottom, height)
}

pub(super) fn anchor_in_view(
    view: Bounds<Pixels>,
    bottom: Pixels,
    height: Pixels,
) -> PopoverAnchor {
    let y = bottom.max(view.top() + height).min(view.bottom());
    PopoverAnchor::Cursor(f32::from(view.center().x), f32::from(y))
}

pub(crate) struct PageMenu<'a, V> {
    pub(crate) id: String,
    pub(crate) anchor: PopoverAnchor,
    pub(crate) width: f32,
    pub(crate) focus: &'a FocusHandle,
    pub(crate) close: fn(&mut V, &mut Context<V>) -> bool,
}

impl<V: 'static> PageMenu<'_, V> {
    pub(crate) fn render(self, content: Div, window: &Window, cx: &mut Context<V>) -> AnyElement {
        let (view, close, menu) = (cx.weak_entity(), self.close, self.focus.clone());
        render_popover_at(
            self.id,
            self.anchor,
            (self.width, 4.0),
            content
                .track_focus(self.focus)
                .tab_group()
                .on_key_down(move |event, window, cx| {
                    let before = window.focused(cx);
                    match event.keystroke.key.as_str() {
                        "down" => window.focus_next(cx),
                        "up" if menu.is_focused(window) => focus_last_row(&menu, window, cx),
                        "up" => window.focus_prev(cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                    if let Some(before) = before.filter(|_| !menu.contains_focused(window, cx)) {
                        window.focus(&before, cx);
                    }
                })
                .into_any_element(),
            move |cx: &mut App| view.update(cx, close).unwrap_or(false),
            window,
            cx,
        )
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

pub(super) fn menu_item<V: 'static>(
    row: MenuRow,
    order: usize,
    palette: &SagePalette,
    cx: &Context<V>,
    run: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> Stateful<Div> {
    row.build_focusable(order, palette)
        .on_click(cx.listener(move |this, _, _, cx| run(this, cx)))
}
