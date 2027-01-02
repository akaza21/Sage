use gpui::{Context, MouseDownEvent, Window};

use super::row_list::ListPage;

pub(super) fn keep_keyboard<V: ListPage>(
    page: &mut V,
    _: &MouseDownEvent,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    if !window.default_prevented() {
        window.prevent_default();
        window.focus(&page.list().focus, cx);
    }
}
