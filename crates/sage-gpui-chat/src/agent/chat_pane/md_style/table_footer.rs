//! Scrollbar and Copy button of a Markdown table.

use gpui::{
    AnyElement, App, ClipboardItem, InteractiveElement as _, IntoElement, ParentElement as _,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use gpui_component::text::TableData;
use gpui_component::{ActiveTheme as _, Icon, IconName, h_flex};

use super::super::md_links::table_needs_horizontal_scroll;
use sage_gpui_core::theme::ui_px;

/// Draws a scrollbar over the bottom edge of a table that `scrolls` and does not fit, and a Copy
/// button below a wide one. `TextView` keeps the table's scroll handle under the table's place in
/// the source, in the same element scope that calls this.
pub(super) fn render_table_footer(
    table: &TableData,
    scrolls: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let place = table.span.as_ref().map_or(0, |span| span.start);
    let scroll = window
        .use_keyed_state(("table-scroll", place), cx, |_, _| ScrollHandle::default())
        .read(cx)
        .clone();
    let copy = table_needs_horizontal_scroll(table).then(|| render_table_copy(table, cx));
    div()
        .w_full()
        .children(scrolls.then(|| Scrollbar::horizontal(&scroll).mode(ScrollbarMode::Always)))
        .children(copy)
        .into_any_element()
}

fn render_table_copy(table: &TableData, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (hover_bg, fg_hover) = (theme.secondary_hover, theme.foreground);
    let md = table.markdown.clone();
    h_flex()
        .w_full()
        .justify_end()
        .px(px(6.0))
        .py(px(2.0))
        .child(
            h_flex()
                .id("copy-md-table")
                .h(px(20.0))
                .px(px(5.0))
                .gap(px(3.0))
                .rounded(px(4.0))
                .items_center()
                .cursor_pointer()
                .text_size(ui_px(10.0))
                .text_color(theme.muted_foreground)
                .hover(move |s| s.bg(hover_bg).text_color(fg_hover))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(md.clone()));
                })
                .child(Icon::new(IconName::Copy).size(px(10.5)))
                .child("Copy"),
        )
}
