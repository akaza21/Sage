use gpui::{AnyElement, Entity, Render, StyleRefinement, Window, div, prelude::*};
use gpui_component::StyledExt as _;

pub fn cached_unless_screen_reader<V: Render>(
    view: Entity<V>,
    style: StyleRefinement,
    window: &Window,
) -> AnyElement {
    if window.is_a11y_active() {
        div().refine_style(&style).child(view).into_any_element()
    } else {
        view.cached(style).into_any_element()
    }
}
