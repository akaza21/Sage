use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement, Pixels, RenderOnce,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::v_flex;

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
        let rows = self.rows.into_iter().enumerate().map(|(index, row)| {
            let (while_held, on_release) = (scroll.clone(), scroll.clone());
            div()
                .flex_none()
                .on_key_down(move |_, _, _| while_held.scroll_to_item(index))
                .on_key_up(move |_, window, _| {
                    on_release.scroll_to_item(index);
                    window.refresh();
                })
                .child(row)
        });
        div()
            .relative()
            .child(
                v_flex()
                    .id(self.id)
                    .max_h(self.max_height)
                    .gap(px(1.0))
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .children(rows),
            )
            .vertical_scrollbar(&scroll)
    }
}
