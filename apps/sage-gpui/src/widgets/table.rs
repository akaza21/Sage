use std::sync::Arc;

use gpui::{AnyElement, FontWeight, SharedString, div, prelude::*, px, uniform_list};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Sizable as _, h_flex, v_flex};
use sage_core::widget_spec::TableFilterBinding;

use super::export::export_table_csv;
use super::nodes::Painter;
use super::state::TableSort;
use crate::mermaid::highlight::{HScrollHeight, ScrollbarMode, axis_locked_hscroll_box};
use crate::mermaid::viewers::compare_cells;
use crate::theme::ui_px;
use crate::ui::words;

const ROW_H: f32 = 26.0;
const MAX_TABLE_BODY_H: f32 = 360.0;

impl Painter<'_> {
    #[expect(
        clippy::too_many_arguments,
        reason = "table renderer mirrors Table WidgetNode fields and filter bindings"
    )]
    pub(super) fn table(
        &self,
        columns: &[String],
        rows: &[Vec<String>],
        sortable: bool,
        caption: Option<&str>,
        filter_by: &[TableFilterBinding],
        search_key: Option<&str>,
        path: &str,
    ) -> AnyElement {
        let p = self.p;
        let local = self.local.read(self.cx);
        let sort = local.sorted.get(path).copied();
        let filtered = local.filter_table_rows(columns, rows, filter_by, search_key);
        let shown = Arc::new(sorted_rows(rows, filtered, sort));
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

        let export_cols = columns.to_vec();
        let export_rows: Vec<Vec<String>> = shown.iter().map(|&idx| rows[idx].clone()).collect();
        let export_title = caption.unwrap_or("widget-table").to_owned();
        let state = self.state.clone();
        let export_btn = Button::new(SharedString::from(format!("widget-tbl-csv-{path}")))
            .xsmall()
            .ghost()
            .label("CSV")
            .tooltip("Export visible table rows as CSV")
            .on_click(move |_, window, cx| {
                let refs: Vec<&[String]> = export_rows.iter().map(Vec::as_slice).collect();
                export_table_csv(
                    &export_title,
                    &export_cols,
                    &refs,
                    state.clone(),
                    window,
                    cx,
                );
            });

        let count = if shown.len() == rows.len() {
            format!("{} rows", rows.len())
        } else {
            format!("{} / {} rows", shown.len(), rows.len())
        };
        let top_bar = h_flex()
            .w_full()
            .justify_between()
            .gap(px(8.0))
            .px(px(10.0))
            .py(px(5.0))
            .border_b_1()
            .border_color(p.hairline)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.title(12.0, caption.unwrap_or("Table")).truncate()),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap(px(6.0))
                    .child(words(10.5, p.text_muted, count).debug_selector({
                        let sel = format!("widget-tbl-count-{path}-{}", shown.len());
                        move || sel
                    }))
                    .child(export_btn),
            );

        let body_el: AnyElement = if shown.is_empty() {
            h_flex()
                .w_full()
                .h(px(64.0))
                .justify_center()
                .child(words(12.0, p.text_muted, "No matching rows."))
                .into_any_element()
        } else {
            let body_h = (shown.len() as f32 * ROW_H + 2.0).clamp(ROW_H, MAX_TABLE_BODY_H);
            let rows_owned: Arc<Vec<Vec<String>>> = Arc::new(rows.to_vec());
            let shown_list = Arc::clone(&shown);
            let path_owned = path.to_owned();
            let list_id =
                SharedString::from(format!("widget-tbl-list-{}-{path}", self.artifact_id));
            let list = uniform_list(list_id, shown.len(), move |range, _, _| {
                range
                    .map(|place| {
                        let row = shown_list[place];
                        let selector = format!("widget-tbl-{path_owned}-r{place}-src-{row}");
                        let cells = rows_owned[row].iter().map(|cell| {
                            words(12.0, p.text_body, cell.clone())
                                .flex_1()
                                .min_w(column_width)
                                .px(px(8.0))
                                .truncate()
                        });
                        h_flex()
                            .debug_selector(move || selector)
                            .w_full()
                            .h(px(ROW_H))
                            .border_b_1()
                            .border_color(p.hairline)
                            .when(place % 2 == 1, |r| r.bg(p.fill_soft))
                            .children(cells)
                    })
                    .collect()
            })
            .size_full();
            div().w_full().h(px(body_h)).child(list).into_any_element()
        };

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
            .child(body_el);
        self.panel()
            .overflow_hidden()
            .child(top_bar)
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

fn sorted_rows(rows: &[Vec<String>], mut shown: Vec<usize>, sort: Option<TableSort>) -> Vec<usize> {
    if let Some(TableSort { column, ascending }) = sort {
        let cell = |row: usize| rows[row].get(column).map_or("", String::as_str);
        shown.sort_by(|&a, &b| {
            let order = compare_cells(cell(a), cell(b)).then(a.cmp(&b));
            if ascending { order } else { order.reverse() }
        });
    }
    shown
}
