//! Markdown table scroll footer and width heuristic (`S-117`).

use gpui::{
    AnyElement, App, ClipboardItem, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::text::TableData;
use gpui_component::{ActiveTheme as _, Icon, IconName, h_flex};

pub fn table_needs_horizontal_scroll(table: &TableData) -> bool {
    let cols = table
        .headers
        .len()
        .max(table.rows.iter().map(Vec::len).max().unwrap_or(0));
    if cols == 0 || cols >= 4 {
        return cols >= 4;
    }
    let mut col_max: Vec<usize> = (0..cols)
        .map(|i| table.headers.get(i).map_or(0, |h| h.chars().count()))
        .collect();
    for row in &table.rows {
        for (i, cell) in row.iter().enumerate().take(cols) {
            col_max[i] = col_max[i].max(cell.chars().count());
        }
    }
    col_max
        .into_iter()
        .map(|c| {
            ((c as f32 * 7.6 + 24.0).max(80.0) / 2.0)
                .clamp(160.0, 420.0)
                .min((c as f32 * 7.6 + 24.0).max(80.0))
        })
        .sum::<f32>()
        > 480.0
}

pub(in crate::agent::chat_pane) fn render_table_scroll_footer(
    table: &TableData,
    cx: &App,
) -> AnyElement {
    if !table_needs_horizontal_scroll(table) {
        return div().into_any_element();
    }
    let (t, md) = (cx.theme(), table.markdown.clone());
    let (hover_bg, fg, fg_hover) = (t.secondary_hover, t.muted_foreground, t.foreground);
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .px(px(6.0))
        .py(px(2.0))
        .text_color(fg)
        .child(
            div()
                .text_size(px(10.5))
                .child("Scroll sideways for more columns →"),
        )
        .child(
            h_flex()
                .id("copy-md-table")
                .h(px(20.0))
                .px(px(5.0))
                .gap(px(3.0))
                .rounded(px(4.0))
                .items_center()
                .cursor_pointer()
                .text_size(px(10.0))
                .hover(move |s| s.bg(hover_bg).text_color(fg_hover))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(md.clone()))
                })
                .child(Icon::new(IconName::Copy).size(px(10.5)))
                .child("Copy"),
        )
        .into_any_element()
}
