use std::collections::HashMap;

use gpui::{
    AnyElement, Corners, Div, FontWeight, Hsla, SharedString, div, prelude::*, px, rgb,
    transparent_black,
};
use gpui_component::chart::{AreaChart, BarChart, LineChart, PieChart};
use gpui_component::{IconName, h_flex, v_flex};
use sage_core::widget_spec::{
    ChartKind, ChartPoint, ChartSeries, DEFAULT_CHART_HEIGHT_PX, WidgetTone,
};

use super::nodes::Painter;
use crate::ui::{tinted_icon, words};

type Legend = Vec<(Hsla, String)>;

struct Bar {
    band: String,
    point: ChartPoint,
    series: String,
    color: Hsla,
}

impl Painter<'_> {
    pub(super) fn chart(
        &self,
        kind: ChartKind,
        title: Option<&str>,
        height: Option<u16>,
        series: &[ChartSeries],
        shows_legend: bool,
        path: &str,
    ) -> AnyElement {
        let key = format!("{}-{path}", self.artifact_id);
        let title = title.map(|title| self.title(12.5, title));
        let filled = series.iter().filter(|series| !series.data.is_empty());
        let filled: Vec<_> = filled
            .enumerate()
            .map(|(place, series)| (series, self.series_color(series, place)))
            .collect();
        let legend = filled
            .iter()
            .map(|(series, color)| (*color, series.name.clone()));
        let legend: Legend = legend.collect();
        let (plot, legend) = match (kind, filled.as_slice()) {
            (_, []) => {
                return self.empty_chart(title, "No data points to display.", &key);
            }
            (ChartKind::Bar, _) => (self.bars(&filled, &key), legend),
            (ChartKind::Line, [(series, color)]) => (line(series, *color, &key), legend),
            (ChartKind::Line | ChartKind::Area, _) => {
                (self.areas(kind == ChartKind::Area, &filled, &key), legend)
            }
            (ChartKind::Pie, [(series, _), ..]) => match self.pie(series, &key) {
                Some(pie) => pie,
                None => {
                    let reason = "Pie chart requires at least one positive value.";
                    return self.empty_chart(title, reason, &key);
                }
            },
        };
        let height = px(f32::from(height.unwrap_or(DEFAULT_CHART_HEIGHT_PX)));
        let id = format!("widget-chart-{key}");
        self.panel()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id)
            .p(px(12.0))
            .gap(px(8.0))
            .children(title.map(Styled::truncate))
            .child(div().w_full().min_w_0().h(height).child(plot))
            .when(shows_legend, |chart| {
                let entries = legend.into_iter().map(|(color, name)| {
                    let name = words(11.0, self.p.text_secondary, name);
                    h_flex().gap(px(5.0)).child(swatch(color)).child(name)
                });
                chart.child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .gap(px(10.0))
                        .pt(px(2.0))
                        .children(entries),
                )
            })
            .into_any_element()
    }

    fn palette_color(&self, place: usize) -> Hsla {
        let p = &self.p;
        let (sky, last) = if p.is_dark {
            (rgb(0x38bdf8), rgb(0x94a3b8).into())
        } else {
            (rgb(0x0284c7), p.text_muted)
        };
        let colors = [
            p.accent,
            p.success,
            p.pr_merged,
            p.warning,
            p.brand_claude,
            sky.into(),
            p.danger,
            last,
        ];
        colors[place % colors.len()]
    }

    fn series_color(&self, series: &ChartSeries, place: usize) -> Hsla {
        let tone = series.tone.filter(|tone| *tone != WidgetTone::Neutral);
        tone.map_or_else(|| self.palette_color(place), |tone| self.tone_color(tone))
    }

    fn bars(&self, filled: &[(&ChartSeries, Hsla)], key: &str) -> AnyElement {
        let is_grouped = filled.len() > 1;
        let bars = filled.iter().flat_map(|(series, color)| {
            series.data.iter().map(move |point| Bar {
                band: if is_grouped {
                    format!("{} · {}", point.label, series.name)
                } else {
                    point.label.clone()
                },
                point: point.clone(),
                series: series.name.clone(),
                color: *color,
            })
        });
        let chart = BarChart::new(bars)
            .id(SharedString::from(format!("widget-bar-{key}")))
            .band(|bar| bar.band.clone())
            .value(|bar| bar.point.value)
            .fill(|bar, _, _, _| bar.color)
            .name(filled[0].0.name.clone())
            .value_axis(true)
            .grid(true)
            .corner_radii(Corners::all(px(3.0)))
            .appear(false);
        if !is_grouped {
            return chart.into_any_element();
        }
        let (strong, muted) = (self.p.text_primary, self.p.text_muted);
        chart
            .tooltip_content(move |bar, _, _| {
                let bold = |text| words(11.0, strong, text).font_weight(FontWeight::SEMIBOLD);
                let series = words(11.0, muted, bar.series.clone());
                let series = h_flex().gap(px(5.0)).child(swatch(bar.color)).child(series);
                v_flex()
                    .gap(px(4.0))
                    .child(bold(bar.point.label.clone()))
                    .child(
                        h_flex()
                            .justify_between()
                            .gap(px(10.0))
                            .child(series)
                            .child(bold(bar.point.value.to_string())),
                    )
            })
            .into_any_element()
    }

    fn areas(&self, is_filled: bool, filled: &[(&ChartSeries, Hsla)], key: &str) -> AnyElement {
        let chart = AreaChart::new(rows_by_label(filled))
            .id(SharedString::from(format!("widget-area-{key}")))
            .x(|(label, _)| label.clone())
            .y_axis(true)
            .grid(true)
            .appear(false);
        let shade = if self.p.is_dark { 0.24 } else { 0.18 };
        let series = filled.iter().enumerate();
        series
            .fold(chart, |chart, (place, (series, color))| {
                let fill = if is_filled {
                    color.opacity(shade)
                } else {
                    transparent_black()
                };
                chart
                    .y(move |(_, values)| values[place])
                    .stroke(*color)
                    .fill(fill)
                    .natural()
                    .name(series.name.clone())
            })
            .into_any_element()
    }

    fn pie(&self, series: &ChartSeries, key: &str) -> Option<(AnyElement, Legend)> {
        let positive = series.data.iter().filter(|point| point.value > 0.0);
        let slices: Vec<_> = positive
            .enumerate()
            .map(|(place, point)| (point.clone(), self.palette_color(place)))
            .collect();
        let total: f64 = slices.iter().map(|(point, _)| point.value).sum();
        let legend = slices.iter().map(|(point, color)| {
            let share = point.value / total * 100.0;
            (*color, format!("{} ({share:.1}%)", point.label))
        });
        let legend = legend.collect();
        (!slices.is_empty()).then(|| {
            let pie = PieChart::new(slices)
                .id(SharedString::from(format!("widget-pie-{key}")))
                .value(|(point, _)| point.value as f32)
                .color(|(_, color)| *color)
                .inner_radius_ratio(0.52)
                .pad_angle(0.03)
                .tooltip_name(|(point, _)| point.label.clone().into())
                .appear(false);
            (pie.into_any_element(), legend)
        })
    }

    fn empty_chart(&self, title: Option<Div>, reason: &'static str, key: &str) -> AnyElement {
        let muted = self.p.text_muted;
        self.panel()
            .id(SharedString::from(format!("widget-chart-empty-{key}")))
            .debug_selector(|| "widget-chart-empty".into())
            .p(px(14.0))
            .gap(px(6.0))
            .children(title)
            .child(
                h_flex()
                    .gap(px(6.0))
                    .child(tinted_icon(IconName::LayoutDashboard, 14.0, muted))
                    .child(words(12.0, muted, reason)),
            )
            .into_any_element()
    }
}

fn line(series: &ChartSeries, color: Hsla, key: &str) -> AnyElement {
    LineChart::new(series.data.clone())
        .id(SharedString::from(format!("widget-line-{key}")))
        .x(|point| point.label.clone())
        .y(|point| point.value)
        .stroke(color)
        .name(series.name.clone())
        .natural()
        .dot()
        .y_axis(true)
        .grid(true)
        .appear(false)
        .into_any_element()
}

fn swatch(color: Hsla) -> Div {
    div().size(px(8.0)).rounded(px(2.0)).bg(color)
}

fn rows_by_label(filled: &[(&ChartSeries, Hsla)]) -> Vec<(String, Vec<f64>)> {
    let mut rows: Vec<(String, Vec<f64>)> = Vec::new();
    let mut places = HashMap::new();
    for (column, (series, _)) in filled.iter().enumerate() {
        for point in &series.data {
            let place = *places.entry(&point.label).or_insert_with(|| {
                rows.push((point.label.clone(), vec![0.0; filled.len()]));
                rows.len() - 1
            });
            rows[place].1[column] = point.value;
        }
    }
    rows
}
