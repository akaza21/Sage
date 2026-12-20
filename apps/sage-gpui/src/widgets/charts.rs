//! Native GPU chart rendering (`0 MB` Chromium) backed by already-linked `gpui_component::chart`.
//!
//! Supports `bar`, `line`, `area`, and `pie` charts with Dark/Light `SagePalette` chart colors,
//! hover tooltips, legends, and graceful empty-data fallbacks.

use std::collections::HashMap;

use gpui::{
    AnyElement, Corners, FontWeight, Hsla, IntoElement, ParentElement as _, SharedString,
    Styled as _, div, prelude::*, px, rgb, transparent_black,
};
use gpui_component::chart::{AreaChart, BarChart, LineChart, PieChart};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_core::widget_spec::{ChartKind, ChartSeries, DEFAULT_CHART_HEIGHT_PX, WidgetTone};

use super::state::tone_color;
use crate::theme::SagePalette;

/// Eight high-contrast chart series colors tuned for Sage Dark & Light surfaces.
pub fn chart_series_palette(p: &SagePalette) -> [Hsla; 8] {
    if p.is_dark {
        [
            p.accent,
            p.success,
            p.pr_merged,
            p.warning,
            p.brand_claude,
            rgb(0x38bdf8).into(),
            p.danger,
            rgb(0x94a3b8).into(),
        ]
    } else {
        [
            p.accent,
            p.success,
            p.pr_merged,
            p.warning,
            p.brand_claude,
            rgb(0x0284c7).into(),
            p.danger,
            p.text_muted,
        ]
    }
}

fn series_color(series: &ChartSeries, index: usize, palette: &[Hsla; 8], p: &SagePalette) -> Hsla {
    match series.tone {
        Some(tone) if tone != WidgetTone::Neutral => tone_color(tone, p),
        _ => palette[index % palette.len()],
    }
}

#[derive(Clone)]
struct BarDatum {
    band: String,
    category: String,
    series_name: String,
    value: f64,
    color: Hsla,
}

#[derive(Clone)]
struct LineDatum {
    label: String,
    value: f64,
}

#[derive(Clone)]
struct MultiRow {
    label: String,
    values: Vec<f64>,
}

#[derive(Clone)]
struct PieDatum {
    label: String,
    value: f64,
    color: Hsla,
}

pub(super) fn render_chart_node(
    kind: ChartKind,
    title: Option<&str>,
    height: Option<u16>,
    series: &[ChartSeries],
    show_legend: bool,
    chart_key: &str,
    p: &SagePalette,
) -> AnyElement {
    let palette = chart_series_palette(p);
    let non_empty: Vec<&ChartSeries> = series.iter().filter(|s| !s.data.is_empty()).collect();
    if non_empty.is_empty() {
        return render_empty_chart(title, "No data points to display.", chart_key, p);
    }

    let chart_h = f32::from(height.unwrap_or(DEFAULT_CHART_HEIGHT_PX));
    let mut legend_entries: Vec<(Hsla, String)> = Vec::new();
    let plot_el: AnyElement = match kind {
        ChartKind::Bar => {
            let mut bars = Vec::new();
            let multi = non_empty.len() > 1;
            for (si, s) in non_empty.iter().enumerate() {
                let color = series_color(s, si, &palette, p);
                legend_entries.push((color, s.name.clone()));
                for pt in &s.data {
                    let band = if multi {
                        format!("{} · {}", pt.label, s.name)
                    } else {
                        pt.label.clone()
                    };
                    bars.push(BarDatum {
                        band,
                        category: pt.label.clone(),
                        series_name: s.name.clone(),
                        value: pt.value,
                        color,
                    });
                }
            }
            let series_label = non_empty[0].name.clone();
            let mut chart = BarChart::new(bars)
                .id(SharedString::from(format!("widget-bar-{chart_key}")))
                .band(|d| d.band.clone())
                .value(|d| d.value)
                .fill(|d, _, _, _| d.color)
                .name(series_label)
                .value_axis(true)
                .grid(true)
                .corner_radii(Corners::all(px(3.0)))
                .appear(false);
            if multi {
                let (fg_title, fg_muted, fg_val) = (p.text_primary, p.text_muted, p.text_primary);
                chart = chart.tooltip_content(move |d, _, _| {
                    v_flex()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fg_title)
                                .child(d.category.clone()),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(div().size(px(8.0)).rounded(px(2.0)).bg(d.color))
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(fg_muted)
                                                .child(d.series_name.clone()),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(fg_val)
                                        .child(format!("{}", d.value)),
                                ),
                        )
                });
            }
            chart.into_any_element()
        }
        ChartKind::Line if non_empty.len() == 1 => {
            let s = non_empty[0];
            let color = series_color(s, 0, &palette, p);
            legend_entries.push((color, s.name.clone()));
            let pts: Vec<LineDatum> = s
                .data
                .iter()
                .map(|pt| LineDatum {
                    label: pt.label.clone(),
                    value: pt.value,
                })
                .collect();
            LineChart::new(pts)
                .id(SharedString::from(format!("widget-line-{chart_key}")))
                .x(|d| d.label.clone())
                .y(|d| d.value)
                .stroke(color)
                .name(s.name.clone())
                .natural()
                .dot()
                .y_axis(true)
                .grid(true)
                .appear(false)
                .into_any_element()
        }
        ChartKind::Line | ChartKind::Area => {
            let filled = kind == ChartKind::Area;
            let rows = align_multi_series(&non_empty);
            let mut area = AreaChart::new(rows)
                .id(SharedString::from(format!("widget-area-{chart_key}")))
                .x(|r| r.label.clone())
                .y_axis(true)
                .grid(true)
                .appear(false);
            for (si, s) in non_empty.iter().enumerate() {
                let color = series_color(s, si, &palette, p);
                legend_entries.push((color, s.name.clone()));
                let fill = if filled {
                    color.opacity(if p.is_dark { 0.24 } else { 0.18 })
                } else {
                    transparent_black()
                };
                area = area
                    .y(move |r| r.values.get(si).copied().unwrap_or(0.0))
                    .stroke(color)
                    .fill(fill)
                    .natural()
                    .name(s.name.clone());
            }
            area.into_any_element()
        }
        ChartKind::Pie => {
            let s = non_empty[0];
            let slices: Vec<PieDatum> = s
                .data
                .iter()
                .filter(|pt| pt.value > 0.0)
                .enumerate()
                .map(|(idx, pt)| PieDatum {
                    label: pt.label.clone(),
                    value: pt.value,
                    color: palette[idx % palette.len()],
                })
                .collect();
            let total: f64 = slices.iter().map(|s| s.value).sum();
            if slices.is_empty() || total <= 0.0 {
                return render_empty_chart(
                    title,
                    "Pie chart requires at least one positive value.",
                    chart_key,
                    p,
                );
            }
            for sl in &slices {
                let share = (sl.value / total) * 100.0;
                legend_entries.push((sl.color, format!("{} ({share:.1}%)", sl.label)));
            }
            PieChart::new(slices)
                .id(SharedString::from(format!("widget-pie-{chart_key}")))
                .value(|d| d.value as f32)
                .color(|d| d.color)
                .inner_radius_ratio(0.52)
                .pad_angle(0.03)
                .tooltip_name(|d| d.label.clone().into())
                .appear(false)
                .into_any_element()
        }
    };

    let chart_dbg = format!("widget-chart-{chart_key}");
    v_flex()
        .id(SharedString::from(chart_dbg.clone()))
        .debug_selector(move || chart_dbg.clone())
        .w_full()
        .min_w_0()
        .p(px(12.0))
        .gap(px(8.0))
        .rounded(px(8.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.hairline)
        .when_some(title, |d, t| {
            d.child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_primary)
                    .truncate()
                    .child(t.to_owned()),
            )
        })
        .child(div().w_full().min_w_0().h(px(chart_h)).child(plot_el))
        .when(show_legend && !legend_entries.is_empty(), |d| {
            d.child(render_legend(&legend_entries, p))
        })
        .into_any_element()
}

fn align_multi_series(series: &[&ChartSeries]) -> Vec<MultiRow> {
    let mut labels: Vec<String> = Vec::new();
    let mut index_by_label: HashMap<&str, usize> = HashMap::new();
    for s in series {
        for pt in &s.data {
            if !index_by_label.contains_key(pt.label.as_str()) {
                let idx = labels.len();
                labels.push(pt.label.clone());
                index_by_label.insert(pt.label.as_str(), idx);
            }
        }
    }
    let mut rows: Vec<MultiRow> = labels
        .into_iter()
        .map(|label| MultiRow {
            label,
            values: vec![0.0; series.len()],
        })
        .collect();
    for (si, s) in series.iter().enumerate() {
        for pt in &s.data {
            if let Some(&ri) = index_by_label.get(pt.label.as_str()) {
                rows[ri].values[si] = pt.value;
            }
        }
    }
    rows
}

fn render_legend(entries: &[(Hsla, String)], p: &SagePalette) -> AnyElement {
    let mut row = h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .items_center()
        .gap(px(10.0))
        .pt(px(2.0));
    for (color, label) in entries {
        row = row.child(
            h_flex()
                .items_center()
                .gap(px(5.0))
                .child(div().size(px(8.0)).rounded(px(2.0)).bg(*color))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(p.text_secondary)
                        .child(label.clone()),
                ),
        );
    }
    row.into_any_element()
}

fn render_empty_chart(
    title: Option<&str>,
    reason: &str,
    chart_key: &str,
    p: &SagePalette,
) -> AnyElement {
    v_flex()
        .id(SharedString::from(format!(
            "widget-chart-empty-{chart_key}"
        )))
        .debug_selector(|| "widget-chart-empty".into())
        .w_full()
        .min_w_0()
        .p(px(14.0))
        .gap(px(6.0))
        .rounded(px(8.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.hairline)
        .when_some(title, |d, t| {
            d.child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_primary)
                    .child(t.to_owned()),
            )
        })
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.0))
                .text_color(p.text_muted)
                .child(
                    Icon::new(IconName::LayoutDashboard)
                        .size(px(14.0))
                        .text_color(p.text_muted),
                )
                .child(reason.to_owned()),
        )
        .into_any_element()
}
