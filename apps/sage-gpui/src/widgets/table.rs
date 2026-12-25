//! Client-side sortable native GPUI table renderer for `WidgetNode::Table`.

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::*, px,
};
use gpui_component::{h_flex, v_flex};

use super::state::{WidgetLocalState, sort_table_row_indices};
use crate::mermaid::highlight::{HScrollHeight, ScrollbarMode, axis_locked_hscroll_box};
use crate::theme::SagePalette;

pub(super) struct TableProps<'a> {
    pub(super) columns: &'a [String],
    pub(super) rows: &'a [Vec<String>],
    pub(super) sortable: bool,
    pub(super) caption: Option<&'a str>,
    pub(super) path: &'a str,
}

pub(super) fn render_table(
    props: &TableProps<'_>,
    local: &Entity<WidgetLocalState>,
    p: &SagePalette,
    cx: &App,
) -> AnyElement {
    let (columns, rows, sortable, caption, path) = (
        props.columns,
        props.rows,
        props.sortable,
        props.caption,
        props.path,
    );
    let sort = local.read(cx).table_sort(path);
    let ordered = sort_table_row_indices(rows, sort);
    let min_col = if columns.len() <= 3 { 84.0 } else { 72.0 };
    let (hover_bg, hover_fg) = (p.row_hover, p.text_primary);

    let mut header_row = h_flex()
        .w_full()
        .bg(p.card)
        .border_b_1()
        .border_color(p.hairline);
    for (ci, col) in columns.iter().enumerate() {
        let arrow = match sort {
            Some((sc, true)) if sc == ci => " ↑",
            Some((sc, false)) if sc == ci => " ↓",
            _ => "",
        };
        let text = format!("{col}{arrow}");
        if sortable {
            let tbl_path = path.to_owned();
            let local_handle = local.clone();
            let id = format!("widget-tbl-sort-{path}-{ci}");
            let dbg = id.clone();
            header_row = header_row.child(
                h_flex()
                    .id(SharedString::from(id))
                    .debug_selector(move || dbg.clone())
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("Sort by {col}")))
                    .flex_1()
                    .min_w(px(min_col))
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_secondary)
                    .cursor_pointer()
                    .hover(move |h| h.bg(hover_bg).text_color(hover_fg))
                    .on_click(move |_, _, cx| {
                        local_handle.update(cx, |st, cx| {
                            st.toggle_table_sort(tbl_path.clone(), ci);
                            cx.notify();
                        });
                    })
                    .child(div().truncate().child(text)),
            );
        } else {
            header_row = header_row.child(
                div()
                    .flex_1()
                    .min_w(px(min_col))
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_secondary)
                    .truncate()
                    .child(text),
            );
        }
    }

    let mut body = v_flex().w_full().min_w_0();
    for (display_idx, row_idx) in ordered.into_iter().enumerate() {
        let row = &rows[row_idx];
        let row_dbg = format!("widget-tbl-{path}-r{display_idx}-src-{row_idx}");
        let mut r = h_flex()
            .debug_selector(move || row_dbg.clone())
            .w_full()
            .border_b_1()
            .border_color(p.hairline)
            .when(display_idx % 2 == 1, |d| d.bg(p.fill_soft));
        for cell in row {
            r = r.child(
                div()
                    .flex_1()
                    .min_w(px(min_col))
                    .px(px(8.0))
                    .py(px(5.0))
                    .text_size(px(12.0))
                    .text_color(p.text_body)
                    .truncate()
                    .child(cell.clone()),
            );
        }
        body = body.child(r);
    }

    v_flex()
        .w_full()
        .min_w_0()
        .rounded(px(8.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.hairline)
        .overflow_hidden()
        .when_some(caption, |d, cap| {
            d.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .px(px(10.0))
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(p.hairline)
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_primary)
                            .truncate()
                            .child(cap.to_owned()),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(p.text_muted)
                            .flex_shrink_0()
                            .child(format!("{} rows", rows.len())),
                    ),
            )
        })
        .child(axis_locked_hscroll_box(
            format!("widget-tbl-scroll-{path}"),
            HScrollHeight::Auto,
            None,
            0.0,
            Some(ScrollbarMode::Always),
            v_flex()
                .w_full()
                .min_w(px(min_col * columns.len() as f32))
                .child(header_row)
                .child(body)
                .into_any_element(),
        ))
        .into_any_element()
}
