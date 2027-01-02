use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::Arc;

use gpui::{AnyElement, FontWeight, SharedString, div, prelude::*, px, uniform_list};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Sizable as _, h_flex, v_flex};
use sage_core::widget_spec::{SharedTableData, TableFilterBinding, table_content_fingerprint};

use super::export::export_table_csv;
use super::nodes::Painter;
use super::state::{CachedTableView, TableSort, WidgetLocalState};
use crate::mermaid::highlight::{HScrollHeight, ScrollbarMode, axis_locked_hscroll_box};
use crate::mermaid::viewers::compare_cells;
use sage_gpui_core::theme::ui_px;
use sage_gpui_core::ui::words;

const ROW_H: f32 = 26.0;
const MAX_TABLE_BODY_H: f32 = 360.0;
const MAX_TABLE_CACHE_ENTRIES: usize = 32;

impl WidgetLocalState {
    fn table_view_fingerprint(
        &self,
        content_fp: u64,
        filter_by: &[TableFilterBinding],
        search_key: Option<&str>,
        sort: Option<TableSort>,
    ) -> u64 {
        let mut h = DefaultHasher::new();
        (self.spec_rev, content_fp, sort).hash(&mut h);
        if let Some(k) = search_key {
            self.strings.get(k).hash(&mut h);
        }
        for b in filter_by {
            b.bind_key.hash(&mut h);
            self.strings.get(&b.bind_key).hash(&mut h);
            self.numbers
                .get(&b.bind_key)
                .map(|v| v.to_bits())
                .hash(&mut h);
            self.bools.get(&b.bind_key).hash(&mut h);
        }
        h.finish()
    }

    pub fn cached_table_view_shared(
        &self,
        path: &str,
        columns: &[String],
        rows: &[Vec<String>],
        filter_by: &[TableFilterBinding],
        search_key: Option<&str>,
        sort: Option<TableSort>,
    ) -> (Arc<SharedTableData>, Arc<[usize]>) {
        let content_fp = table_content_fingerprint(columns, rows);
        let fp = self.table_view_fingerprint(content_fp, filter_by, search_key, sort);
        let mut cache = self.table_cache.borrow_mut();
        if let Some(entry) = cache.get(path)
            && entry.state_hash == fp
            && entry.data.matches(self.spec_rev, content_fp)
        {
            return (Arc::clone(&entry.data), Arc::clone(&entry.shown));
        }
        let data = cache
            .get(path)
            .filter(|e| e.data.matches(self.spec_rev, content_fp))
            .map(|e| Arc::clone(&e.data))
            .unwrap_or_else(|| {
                Arc::new(SharedTableData::from_parts(
                    self.spec_rev,
                    columns.to_vec(),
                    rows.to_vec(),
                ))
            });
        let filtered = self.filter_table_rows(&data.columns, &data.rows, filter_by, search_key);
        let shown: Arc<[usize]> = Arc::from(sorted_rows(&data.rows, filtered, sort));
        self.table_builds
            .set(self.table_builds.get().saturating_add(1));
        if cache.len() >= MAX_TABLE_CACHE_ENTRIES && !cache.contains_key(path) {
            cache.clear();
        }
        cache.insert(
            path.to_owned(),
            CachedTableView {
                state_hash: fp,
                data: Arc::clone(&data),
                shown: Arc::clone(&shown),
            },
        );
        (data, shown)
    }
}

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
        let (table_data, shown) =
            local.cached_table_view_shared(path, columns, rows, filter_by, search_key, sort);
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

        let (export_data, export_shown) = (Arc::clone(&table_data), Arc::clone(&shown));
        let export_title = caption.unwrap_or("widget-table").to_owned();
        let state = self.state.clone();
        let export_btn = Button::new(SharedString::from(format!("widget-tbl-csv-{path}")))
            .xsmall()
            .ghost()
            .label("CSV")
            .tooltip("Export visible table rows as CSV")
            .on_click(move |_, window, cx| {
                let refs: Vec<&[String]> = export_shown
                    .iter()
                    .filter_map(|&idx| export_data.rows.get(idx).map(Vec::as_slice))
                    .collect();
                export_table_csv(
                    &export_title,
                    &export_data.columns,
                    &refs,
                    state.clone(),
                    window,
                    cx,
                );
            });

        let table_label = caption.unwrap_or("Table").to_owned();
        let table_quote = format!("{table_label} ({} rows)", shown.len());
        let comment_bar =
            self.inline_comment_bar("Table", path, table_label.clone(), table_quote.clone());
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
                    .items_center()
                    .gap(px(6.0))
                    .child(words(10.5, p.text_muted, count).debug_selector({
                        let sel = format!("widget-tbl-count-{path}-{}", shown.len());
                        move || sel
                    }))
                    .children(comment_bar)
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
            let data_owned = Arc::clone(&table_data);
            let shown_list = Arc::clone(&shown);
            let path_owned = path.to_owned();
            let list_id =
                SharedString::from(format!("widget-tbl-list-{}-{path}", self.artifact_id));
            let list = uniform_list(list_id, shown.len(), move |range, _, _| {
                range
                    .map(|place| {
                        let row = shown_list[place];
                        let selector = format!("widget-tbl-{path_owned}-r{place}-src-{row}");
                        let cells = data_owned.rows[row].iter().map(|cell| {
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
        let panel = self
            .panel()
            .overflow_hidden()
            .child(top_bar)
            .child(axis_locked_hscroll_box(
                format!("widget-tbl-scroll-{path}"),
                HScrollHeight::Auto,
                None,
                0.0,
                Some(ScrollbarMode::Always),
                grid.into_any_element(),
            ));
        self.wrap_block("Table", path, table_label, table_quote, true, panel)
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
