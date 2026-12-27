use gpui::{AnyElement, FontWeight, div, prelude::*, px};
use gpui_component::{h_flex, v_flex};

use super::nodes::Painter;
use super::state::TableSort;
use crate::mermaid::highlight::{HScrollHeight, ScrollbarMode, axis_locked_hscroll_box};
use crate::mermaid::viewers::compare_cells;
use crate::theme::ui_px;
use crate::ui::words;

impl Painter<'_> {
    pub(super) fn table(
        &self,
        columns: &[String],
        rows: &[Vec<String>],
        sortable: bool,
        caption: Option<&str>,
        path: &str,
    ) -> AnyElement {
        let p = self.p;
        let sort = self.local.read(self.cx).sorted.get(path).copied();
        let column_width = px(if columns.len() <= 3 { 84.0 } else { 72.0 });
        let header = columns.iter().enumerate().map(|(column, name)| {
            let arrow = match sort.filter(|sort| sort.column == column) {
                Some(sort) if sort.ascending => " ↑",
                Some(_) => " ↓",
                None => "",
            };
            let text = words(11.5, p.text_secondary, format!("{name}{arrow}"))
                .font_weight(FontWeight::SEMIBOLD)
                .truncate();
            if !sortable {
                return text
                    .flex_1()
                    .min_w(column_width)
                    .px(px(8.0))
                    .py(px(6.0))
                    .into_any_element();
            }
            let id = format!("widget-tbl-sort-{path}-{column}");
            let table = path.to_owned();
            self.button(id, format!("Sort by {name}"), move |local| {
                local.sort_by(table.clone(), column);
            })
            .flex_1()
            .min_w(column_width)
            .px(px(8.0))
            .py(px(6.0))
            .text_size(ui_px(11.5))
            .text_color(p.text_secondary)
            .font_weight(FontWeight::SEMIBOLD)
            .hover(move |header| header.bg(p.row_hover).text_color(p.text_primary))
            .child(div().truncate().child(format!("{name}{arrow}")))
            .into_any_element()
        });
        let shown = sorted_rows(rows, sort).into_iter().enumerate();
        let body = shown.map(|(place, row)| {
            let selector = format!("widget-tbl-{path}-r{place}-src-{row}");
            let cells = rows[row].iter().map(|cell| {
                words(12.0, p.text_body, cell.clone())
                    .flex_1()
                    .min_w(column_width)
                    .px(px(8.0))
                    .py(px(5.0))
                    .truncate()
            });
            h_flex()
                .debug_selector(move || selector)
                .w_full()
                .border_b_1()
                .border_color(p.hairline)
                .when(place % 2 == 1, |row| row.bg(p.fill_soft))
                .children(cells)
        });
        let grid = v_flex()
            .w_full()
            .min_w(column_width * columns.len() as f32)
            .child(
                h_flex()
                    .w_full()
                    .bg(p.card)
                    .border_b_1()
                    .border_color(p.hairline)
                    .children(header),
            )
            .children(body);
        self.panel()
            .overflow_hidden()
            .children(caption.map(|caption| {
                let count = format!("{} rows", rows.len());
                h_flex()
                    .w_full()
                    .justify_between()
                    .px(px(10.0))
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(p.hairline)
                    .child(self.title(12.0, caption).truncate())
                    .child(words(10.5, p.text_muted, count).flex_shrink_0())
            }))
            .child(axis_locked_hscroll_box(
                format!("widget-tbl-scroll-{path}"),
                HScrollHeight::Auto,
                None,
                0.0,
                Some(ScrollbarMode::Always),
                grid.into_any_element(),
            ))
            .into_any_element()
    }
}

fn sorted_rows(rows: &[Vec<String>], sort: Option<TableSort>) -> Vec<usize> {
    let mut shown: Vec<_> = (0..rows.len()).collect();
    if let Some(TableSort { column, ascending }) = sort {
        let cell = |row: usize| rows[row].get(column).map_or("", String::as_str);
        shown.sort_by(|&a, &b| {
            let order = compare_cells(cell(a), cell(b));
            if ascending { order } else { order.reverse() }
        });
    }
    shown
}
