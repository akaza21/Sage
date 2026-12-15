//! Virtualized GPUI interactive table viewer for RFC 4180 CSV/TSV artifacts.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, ViewElement, Window,
    div, prelude::*, px, uniform_list,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};

use super::super::card::copy_toast;
use super::super::export::{export_raw_bytes, sanitize_filename_stem};
pub use super::csv_parse::{
    CsvSort, CsvTable, MAX_CSV_BYTES, MAX_CSV_COLS, MAX_CSV_ROWS, SortDirection, parse_csv,
    sort_and_filter_rows,
};
use crate::state::WorkbenchState;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

struct CsvViewerState {
    sort: Option<CsvSort>,
    filter_input: Entity<InputState>,
    _sub: Subscription,
}

struct CsvViewerView {
    id: String,
    title: String,
    source: String,
    delimiter: Option<char>,
    state: Entity<WorkbenchState>,
    palette: SagePalette,
}

impl RenderOnce for CsvViewerView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (p, id) = (self.palette, self.id);
        let vs = window.use_keyed_state(
            SharedString::from(format!("csv-viewer-state-{id}")),
            cx,
            |window, cx| {
                let filter_input =
                    cx.new(|cx| InputState::new(window, cx).placeholder("Filter rows..."));
                let sub = cx.subscribe_in(&filter_input, window, |_, _, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change | InputEvent::PressEnter { .. }) {
                        cx.notify();
                    }
                });
                CsvViewerState {
                    sort: None,
                    filter_input,
                    _sub: sub,
                }
            },
        );
        let (sort, filter_input) = {
            let st = vs.read(cx);
            (st.sort, st.filter_input.clone())
        };
        let filter_val = filter_input.read(cx).value().to_string();
        let table = Arc::new(parse_csv(&self.source, self.delimiter));
        let visible_rows = Arc::new(sort_and_filter_rows(&table, &filter_val, sort));
        let kind_badge = if table.delimiter == '\t' {
            "TSV"
        } else {
            "CSV"
        };
        let count_text = if filter_val.trim().is_empty() {
            format!("{} rows · {} cols", table.row_count(), table.col_count())
        } else {
            format!(
                "{} / {} rows · {} cols",
                visible_rows.len(),
                table.row_count(),
                table.col_count()
            )
        };
        let (copy_src, copy_wb) = (self.source.clone(), self.state.clone());
        let (exp_src, exp_title, exp_wb) = (self.source, self.title, self.state);
        let ext = if table.delimiter == '\t' {
            "tsv"
        } else {
            "csv"
        };

        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .px(px(10.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(p.hairline)
            .child(
                h_flex()
                    .gap(px(6.0))
                    .items_center()
                    .min_w_0()
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(p.row_selected)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.accent_text)
                            .child(kind_badge),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(p.text_muted)
                            .truncate()
                            .child(if table.truncated {
                                format!("{count_text} (capped)")
                            } else {
                                count_text
                            }),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(6.0))
                    .items_center()
                    .flex_shrink_0()
                    .child(
                        div()
                            .w(px(150.0))
                            .child(Input::new(&filter_input).xsmall().cleanable(true)),
                    )
                    .child(
                        Button::new(SharedString::from(format!("{id}-csv-copy")))
                            .xsmall()
                            .ghost()
                            .compact()
                            .icon(IconName::Copy)
                            .tooltip("Copy table")
                            .on_click(move |_, _, cx| {
                                copy_toast(
                                    copy_src.clone(),
                                    "Copied CSV data",
                                    copy_wb.clone(),
                                    cx,
                                );
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("{id}-csv-exp")))
                            .xsmall()
                            .ghost()
                            .label("Export")
                            .tooltip("Export CSV file")
                            .on_click(move |_, window, cx| {
                                let name = format!("{}.{ext}", sanitize_filename_stem(&exp_title));
                                export_raw_bytes(
                                    exp_src.as_bytes().to_vec(),
                                    &name,
                                    "CSV",
                                    exp_wb.clone(),
                                    window,
                                    cx,
                                );
                            }),
                    ),
            );

        let table_body = render_table_body(&id, table, visible_rows, sort, vs, p);
        v_flex()
            .w_full()
            .rounded(px(10.0))
            .bg(p.card)
            .border_1()
            .border_color(p.hairline)
            .overflow_hidden()
            .child(header)
            .child(table_body)
    }
}

fn render_table_body(
    id: &str,
    table: Arc<CsvTable>,
    visible_rows: Arc<Vec<usize>>,
    sort: Option<CsvSort>,
    vs: Entity<CsvViewerState>,
    p: SagePalette,
) -> AnyElement {
    let (col_w, row_num_w) = (148.0f32, 44.0f32);
    let total_w = (row_num_w + table.col_count() as f32 * col_w).max(360.0);
    let mut head_row = h_flex()
        .w(px(total_w))
        .h(px(28.0))
        .bg(p.subcard)
        .border_b_1()
        .border_color(p.hairline)
        .child(
            div()
                .w(px(row_num_w))
                .px(px(6.0))
                .flex_shrink_0()
                .text_right()
                .text_size(px(10.5))
                .text_color(p.text_dim)
                .child("#"),
        );
    for (col_idx, col_name) in table.headers.iter().enumerate() {
        let arrow = match sort {
            Some(s) if s.col == col_idx && s.dir == SortDirection::Asc => " ▲",
            Some(s) if s.col == col_idx && s.dir == SortDirection::Desc => " ▼",
            _ => "",
        };
        let vs_click = vs.clone();
        head_row = head_row.child(
            h_flex()
                .id(SharedString::from(format!("{id}-col-{col_idx}")))
                .w(px(col_w))
                .h_full()
                .px(px(8.0))
                .items_center()
                .flex_shrink_0()
                .border_l_1()
                .border_color(p.hairline)
                .cursor_pointer()
                .hover(|h| h.bg(p.row_hover))
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_primary)
                .on_click(move |_, _, cx| {
                    vs_click.update(cx, |s, cx| {
                        s.sort = match s.sort {
                            Some(CsvSort {
                                col,
                                dir: SortDirection::Asc,
                            }) if col == col_idx => Some(CsvSort {
                                col: col_idx,
                                dir: SortDirection::Desc,
                            }),
                            Some(CsvSort {
                                col,
                                dir: SortDirection::Desc,
                            }) if col == col_idx => None,
                            _ => Some(CsvSort {
                                col: col_idx,
                                dir: SortDirection::Asc,
                            }),
                        };
                        cx.notify();
                    });
                })
                .child(div().truncate().child(format!("{col_name}{arrow}"))),
        );
    }

    let vis_count = visible_rows.len();
    if vis_count == 0 {
        return div()
            .w_full()
            .h(px(96.0))
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(p.text_muted)
            .child("No matching rows.")
            .into_any_element();
    }

    let list = uniform_list(
        SharedString::from(format!("{id}-csv-rows")),
        vis_count,
        move |range, _, _| {
            range
                .map(|vis_i| {
                    let row_idx = visible_rows[vis_i];
                    let mut r = h_flex()
                        .w(px(total_w))
                        .h(px(26.0))
                        .items_center()
                        .border_b_1()
                        .border_color(p.hairline)
                        .when(vis_i % 2 == 1, |d| d.bg(p.subcard))
                        .child(
                            div()
                                .w(px(row_num_w))
                                .px(px(6.0))
                                .flex_shrink_0()
                                .text_right()
                                .font_family(MONO_FONT_FAMILY)
                                .text_size(px(10.5))
                                .text_color(p.text_dim)
                                .child((row_idx + 1).to_string()),
                        );
                    for cell in &table.rows[row_idx] {
                        r = r.child(
                            div()
                                .w(px(col_w))
                                .px(px(8.0))
                                .flex_shrink_0()
                                .truncate()
                                .border_l_1()
                                .border_color(p.hairline)
                                .text_size(px(11.5))
                                .text_color(p.text_body)
                                .child(cell.clone()),
                        );
                    }
                    r.into_any_element()
                })
                .collect()
        },
    )
    .size_full();

    let body_h = ((vis_count as f32 * 26.0) + 12.0).clamp(100.0, 420.0);
    crate::mermaid::highlight::axis_locked_hscroll_box(
        format!("{id}-csv-hscroll"),
        crate::mermaid::highlight::HScrollHeight::Auto,
        None,
        0.0,
        crate::mermaid::highlight::ScrollbarMode::Hover,
        v_flex()
            .w(px(total_w))
            .child(head_row)
            .child(div().w(px(total_w)).h(px(body_h)).child(list))
            .into_any_element(),
    )
}

/// Renders an interactive RFC 4180 CSV/TSV table viewer with sort, filter, and virtualization.
pub fn render_csv_viewer(
    id: impl Into<String>,
    title: impl Into<String>,
    source: &str,
    delimiter: Option<char>,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    ViewElement::new(CsvViewerView {
        id: id.into(),
        title: title.into(),
        source: source.to_owned(),
        delimiter,
        state,
        palette: *p,
    })
    .into_any_element()
}
