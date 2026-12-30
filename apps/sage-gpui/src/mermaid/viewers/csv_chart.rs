//! Native GPUI Quick Charts (`Bar | Line | Area | Pie`) and stats footer for CSV/TSV artifacts.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::Arc;

use gpui::{
    AnyElement, App, Corners, Entity, FontWeight, Hsla, SharedString, Window, div, prelude::*, px,
    transparent_black,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::chart::{AreaChart, BarChart, LineChart, PieChart};
use gpui_component::{Sizable as _, h_flex, v_flex};
use sage_core::widget_spec::{BarMode, ChartSeries};

use super::ArtifactFile;
use super::csv_parse::CsvTable;
use super::csv_stats::{CsvChartKind, CsvViewerState, build_csv_chart_series};
use crate::theme::{SagePalette, ui_px};
use crate::ui::{Labeled as _, words};
use crate::widgets::export::export_chart_png;
use crate::widgets::grouped_bar::{GroupedBarPlot, MultiBarGroup, widget_palette_color};

const MAX_SERIES: usize = 4;

#[expect(
    clippy::too_many_arguments,
    reason = "CSV chart builder takes table, filtered row indices, cache key, viewer state, and column choices"
)]
pub(super) fn render_csv_chart_view(
    file: &ArtifactFile,
    table: &CsvTable,
    rows: &[usize],
    rows_hash: u64,
    viewer: Entity<CsvViewerState>,
    kind: CsvChartKind,
    x_col: usize,
    y_cols: &[usize],
    numeric_cols: &[usize],
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let (id, p) = (&file.id, file.palette);
    let col_count = table.headers.len();
    let x_col = x_col.min(col_count.saturating_sub(1));
    let active_y: Vec<usize> = y_cols
        .iter()
        .copied()
        .filter(|&c| c < col_count)
        .take(if kind == CsvChartKind::Pie {
            1
        } else {
            MAX_SERIES
        })
        .collect();

    let kind_pills = CsvChartKind::ALL.into_iter().map(|k| {
        let active = k == kind;
        let v = viewer.clone();
        let pill_id = format!("{id}-csv-ck-{}", k.label().to_ascii_lowercase());
        h_flex()
            .id(SharedString::from(pill_id.clone()))
            .debug_selector(move || pill_id)
            .h(px(22.0))
            .px(px(7.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .text_size(ui_px(11.0))
            .labeled(k.label())
            .when(active, |d| {
                d.bg(p.accent_surface)
                    .text_color(p.accent_text)
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!active, |d| {
                d.text_color(p.text_muted)
                    .hover(move |h| h.bg(p.row_hover).text_color(p.text_primary))
            })
            .on_click(move |_, _, cx| {
                v.update(cx, |st, cx| {
                    st.chart_kind = k;
                    cx.notify();
                });
            })
            .child(k.label())
    });

    let x_name = table.headers.get(x_col).map_or("Col 1", String::as_str);
    let v_x = viewer.clone();
    let x_btn = h_flex()
        .id(SharedString::from(format!("{id}-csv-x-pick")))
        .debug_selector(|| "csv-chart-x".into())
        .h(px(22.0))
        .px(px(7.0))
        .gap(px(4.0))
        .rounded(px(5.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.hairline)
        .cursor_pointer()
        .labeled("Cycle X axis column")
        .hover(move |h| h.bg(p.row_hover))
        .on_click(move |_, _, cx| {
            if col_count > 1 {
                v_x.update(cx, |st, cx| {
                    st.x_col = Some((x_col + 1) % col_count);
                    cx.notify();
                });
            }
        })
        .child(words(10.5, p.text_muted, "X:"))
        .child(words(11.0, p.text_primary, x_name.to_owned()).font_weight(FontWeight::MEDIUM));

    let y_pills = numeric_cols.iter().take(8).map(|&col| {
        let on = active_y.contains(&col);
        let name = table.headers[col].clone();
        let v_y = viewer.clone();
        let y_id = format!("{id}-csv-y-{col}");
        h_flex()
            .id(SharedString::from(y_id.clone()))
            .debug_selector(move || y_id)
            .h(px(22.0))
            .px(px(7.0))
            .rounded(px(5.0))
            .border_1()
            .border_color(if on { p.accent } else { p.hairline })
            .bg(if on { p.accent_surface } else { p.subcard })
            .text_size(ui_px(11.0))
            .text_color(if on { p.accent_text } else { p.text_muted })
            .cursor_pointer()
            .labeled(format!("Toggle series {name}"))
            .on_click(move |_, _, cx| {
                v_y.update(cx, |st, cx| {
                    if let Some(pos) = st.y_cols.iter().position(|&c| c == col) {
                        if st.y_cols.len() > 1 {
                            st.y_cols.remove(pos);
                        }
                    } else if st.y_cols.len() < MAX_SERIES {
                        st.y_cols.push(col);
                    }
                    cx.notify();
                });
            })
            .child(name)
    });

    if active_y.is_empty() || rows.is_empty() {
        return v_flex()
            .w_full()
            .p(px(12.0))
            .gap(px(8.0))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .children(kind_pills)
                    .child(x_btn),
            )
            .child(h_flex().w_full().h(px(120.0)).justify_center().child(words(
                12.0,
                p.text_muted,
                "No numeric columns detected for charting.",
            )))
            .into_any_element();
    }

    let mut ch = DefaultHasher::new();
    (rows_hash, x_col, &active_y).hash(&mut ch);
    let chart_key = SharedString::from(format!("{id}-csv-chart-{}", ch.finish()));
    let chart_data = window
        .use_keyed_state(chart_key, cx, |_, _| {
            Arc::new(build_csv_chart_series(table, rows, x_col, &active_y))
        })
        .read(cx)
        .clone();
    let series_data: Vec<(ChartSeries, Hsla)> = chart_data
        .series
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.data.is_empty())
        .map(|(si, s)| (s.clone(), widget_palette_color(&p, si)))
        .collect();
    if series_data.is_empty() {
        return v_flex()
            .w_full()
            .p(px(12.0))
            .gap(px(8.0))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .children(kind_pills)
                    .child(x_btn),
            )
            .child(h_flex().w_full().h(px(120.0)).justify_center().child(words(
                12.0,
                p.text_muted,
                "No numeric values in selected columns.",
            )))
            .into_any_element();
    }

    let plot = build_csv_plot(id, kind, &series_data, p);
    let (export_series, export_title, state) =
        (series_data.clone(), file.title.clone(), file.state.clone());
    let png_btn = Button::new(SharedString::from(format!("{id}-csv-chart-png")))
        .xsmall()
        .ghost()
        .label("PNG")
        .tooltip("Export chart as PNG")
        .on_click(move |_, window, cx| {
            export_chart_png(
                kind.widget_kind(),
                BarMode::Grouped,
                0.52,
                &export_title,
                export_series.clone(),
                p,
                state.clone(),
                window,
                cx,
            );
        });
    let legend = h_flex()
        .w_full()
        .flex_wrap()
        .justify_between()
        .gap(px(8.0))
        .child(
            h_flex()
                .flex_wrap()
                .gap(px(10.0))
                .children(series_data.iter().map(|(s, c)| {
                    h_flex()
                        .gap(px(5.0))
                        .child(div().size(px(8.0)).rounded(px(2.0)).bg(*c))
                        .child(words(11.0, p.text_secondary, s.name.clone()))
                })),
        )
        .children(
            chart_data
                .truncation_note()
                .map(|note| words(10.5, p.text_muted, note)),
        );
    let bar = v_flex()
        .w_full()
        .gap(px(6.0))
        .child(
            h_flex()
                .w_full()
                .justify_between()
                .gap(px(6.0))
                .child(
                    h_flex()
                        .p(px(2.0))
                        .gap(px(2.0))
                        .rounded(px(6.0))
                        .bg(p.subcard)
                        .border_1()
                        .border_color(p.hairline)
                        .children(kind_pills),
                )
                .child(png_btn),
        )
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .gap(px(6.0))
                .child(x_btn)
                .children(y_pills),
        );

    v_flex()
        .debug_selector(|| "csv-chart-view".into())
        .w_full()
        .p(px(10.0))
        .gap(px(8.0))
        .child(bar)
        .child(div().w_full().h(px(240.0)).child(plot))
        .child(legend)
        .into_any_element()
}

fn multi_rows(multi: &[(ChartSeries, Hsla)]) -> Vec<(String, Vec<f64>)> {
    let mut rows: Vec<(String, Vec<f64>)> = Vec::new();
    let mut places = HashMap::new();
    for (si, (series, _)) in multi.iter().enumerate() {
        for pt in &series.data {
            let at = *places.entry(&pt.label).or_insert_with(|| {
                rows.push((pt.label.clone(), vec![0.0; multi.len()]));
                rows.len() - 1
            });
            rows[at].1[si] = pt.value;
        }
    }
    rows
}

fn build_csv_plot(
    id: &str,
    kind: CsvChartKind,
    series: &[(ChartSeries, Hsla)],
    p: SagePalette,
) -> AnyElement {
    match (kind, series) {
        (CsvChartKind::Bar, [(first, color)]) => {
            let color = *color;
            BarChart::new(first.data.clone())
                .id(SharedString::from(format!("{id}-csv-bar")))
                .band(|pt| pt.label.clone())
                .value(|pt| pt.value)
                .fill(move |_, _, _, _| color)
                .name(first.name.clone())
                .value_axis(true)
                .grid(true)
                .corner_radii(Corners::all(px(3.0)))
                .appear(false)
                .into_any_element()
        }
        (CsvChartKind::Bar, multi) => {
            let groups = multi_rows(multi)
                .into_iter()
                .map(|(label, values)| MultiBarGroup {
                    label: label.into(),
                    values,
                })
                .collect();
            GroupedBarPlot::new(
                SharedString::from(format!("{id}-csv-gbar")),
                groups,
                multi.iter().map(|(s, _)| s.name.clone().into()).collect(),
                multi.iter().map(|(_, c)| *c).collect(),
                BarMode::Grouped,
            )
            .into_any_element()
        }
        (CsvChartKind::Line, [(first, color)]) => LineChart::new(first.data.clone())
            .id(SharedString::from(format!("{id}-csv-line")))
            .x(|pt| pt.label.clone())
            .y(|pt| pt.value)
            .stroke(*color)
            .name(first.name.clone())
            .natural()
            .dot()
            .y_axis(true)
            .grid(true)
            .appear(false)
            .into_any_element(),
        (CsvChartKind::Line | CsvChartKind::Area, multi) => {
            let filled = kind == CsvChartKind::Area;
            let shade = if p.is_dark { 0.24 } else { 0.18 };
            let chart = AreaChart::new(multi_rows(multi))
                .id(SharedString::from(format!("{id}-csv-area")))
                .x(|(l, _)| l.clone())
                .y_axis(true)
                .grid(true)
                .appear(false);
            multi
                .iter()
                .enumerate()
                .fold(chart, |c, (si, (s, color))| {
                    let fill = if filled {
                        color.opacity(shade)
                    } else {
                        transparent_black()
                    };
                    c.y(move |(_, vals)| vals[si])
                        .stroke(*color)
                        .fill(fill)
                        .natural()
                        .name(s.name.clone())
                })
                .into_any_element()
        }
        (CsvChartKind::Pie, [(first, _), ..]) => {
            let slices: Vec<_> = first
                .data
                .iter()
                .filter(|pt| pt.value > 0.0)
                .enumerate()
                .map(|(i, pt)| (pt.clone(), widget_palette_color(&p, i)))
                .collect();
            if slices.is_empty() {
                return h_flex()
                    .size_full()
                    .justify_center()
                    .child(words(
                        12.0,
                        p.text_muted,
                        "Pie chart requires positive values.",
                    ))
                    .into_any_element();
            }
            PieChart::new(slices)
                .id(SharedString::from(format!("{id}-csv-pie")))
                .value(|(pt, _)| pt.value as f32)
                .color(|(_, c)| *c)
                .inner_radius_ratio(0.52)
                .pad_angle(0.03)
                .tooltip_name(|(pt, _)| pt.label.clone().into())
                .appear(false)
                .into_any_element()
        }
        _ => div().into_any_element(),
    }
}
