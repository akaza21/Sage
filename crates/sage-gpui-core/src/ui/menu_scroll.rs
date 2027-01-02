use gpui::{
    AnyElement, App, IntoElement, ParentElement, Pixels, RenderOnce, ScrollHandle, SharedString,
    Styled as _, Window, div, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::v_flex;

use super::keyboard_stop::follow_keyboard;

#[derive(IntoElement)]
pub struct MenuScroll {
    id: SharedString,
    max_height: Pixels,
    rows: Vec<AnyElement>,
}

impl MenuScroll {
    pub fn new(id: impl Into<SharedString>, max_height: Pixels) -> Self {
        Self {
            id: id.into(),
            max_height,
            rows: Vec::new(),
        }
    }
}

impl ParentElement for MenuScroll {
    fn extend(&mut self, rows: impl IntoIterator<Item = AnyElement>) {
        self.rows.extend(rows);
    }
}

impl RenderOnce for MenuScroll {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scroll = window
            .use_keyed_state(self.id.clone(), cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();
        let rows = v_flex().flex_none().gap(px(1.0)).children(self.rows);
        let area = v_flex().max_h(self.max_height).child(rows);
        div()
            .relative()
            .child(follow_keyboard(area, self.id, &scroll))
            .vertical_scrollbar(&scroll)
    }
}
