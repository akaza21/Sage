use std::collections::HashMap;

use gpui::{
    AnyElement, Corners, Div, FontWeight, Hsla, SharedString, div, prelude::*, px, rgb,
    transparent_black,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::chart::{AreaChart, BarChart, LineChart, PieChart};
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use sage_core::widget_spec::{
    BarMode, ChartKind, ChartPoint, ChartSeries, DEFAULT_CHART_HEIGHT_PX, WidgetTone,
};

use super::export::export_chart_png;
use super::grouped_bar::{GroupedBarPlot, MultiBarGroup};
use super::nodes::{ChartSpecRef, Painter};
use super::state::format_compact_number;
use crate::ui::{tinted_icon, words};

type Legend = Vec<(Hsla, String)>;

struct SingleBar {
    point: ChartPoint,
    color: Hsla,
}

impl Painter<'_> {
    pub(super) fn chart(&self, cfg: ChartSpecRef<'_>, path: &str) -> AnyElement {
        let key = format!("{}-{path}", self.artifact_id);
        let filtered = self.local.read(self.cx).filter_series(
            cfg.series,
            cfg.filter_key,
            cfg.toggle_series_key,
            cfg.scale_key,
            cfg.min_value_key,
        );
        let filled: Vec<(&ChartSeries, Hsla)> = filtered
            .iter()
            .filter(|s| !s.data.is_empty())
            .enumerate()
            .map(|(place, s)| (s, self.series_color(s, place)))
            .collect();
        let legend: Legend = filled
            .iter()
            .map(|(s, color)| (*color, s.name.clone()))
            .collect();
        let inner_radius = cfg.inner_radius.unwrap_or(0.52).clamp(0.0, 0.85);
        let title_text = cfg.title.unwrap_or("Chart");
        let empty = |reason| self.empty_chart(cfg.title.map(|t| self.title(12.5, t)), reason, &key);
        let (plot, legend) = match (cfg.kind, filled.as_slice()) {
            (_, []) => return empty("No data points to display."),
            (ChartKind::Bar, [(series, color)]) => (self.single_bars(series, *color, &key), legend),
            (ChartKind::Bar, _) => (self.multi_bars(&filled, cfg.bar_mode, &key), legend),
            (ChartKind::Line, [(series, color)]) => (line(series, *color, &key), legend),
            (ChartKind::Line | ChartKind::Area, _) => (
                self.areas(cfg.kind == ChartKind::Area, &filled, &key),
                legend,
            ),
            (ChartKind::Pie, [(series, _), ..]) => {
                match self.pie(series, inner_radius, cfg.center_label, &key) {
                    Some(pie) => pie,
                    None => return empty("Pie chart requires at least one positive value."),
                }
            }
            (ChartKind::Radar, _) => (self.radar(&filled, &key), legend),
            (ChartKind::Candlestick, [(series, _), ..]) => match self.candlestick(series, &key) {
                Some(el) => (el, legend),
                None => return empty("Candlestick chart requires open/high/low/close values."),
            },
            (ChartKind::Sankey, [(series, _), ..]) => match self.sankey(series, &key) {
                Some(el) => (el, Vec::new()),
                None => return empty("Sankey chart requires links with positive values."),
            },
        };
        let export_series: Vec<(ChartSeries, Hsla)> =
            filled.iter().map(|(s, c)| ((*s).clone(), *c)).collect();
        let export_title = title_text.to_owned();
        let (kind, bar_mode, state, p) = (cfg.kind, cfg.bar_mode, self.state.clone(), self.p);
        let export_btn = Button::new(SharedString::from(format!("widget-chart-png-{key}")))
            .xsmall()
            .ghost()
            .label("PNG")
            .tooltip("Export chart as PNG")
            .on_click(move |_, window, cx| {
                export_chart_png(
                    kind,
                    bar_mode,
                    inner_radius,
                    &export_title,
                    export_series.clone(),
                    p,
                    state.clone(),
                    window,
                    cx,
                );
            });
        let header = h_flex()
            .w_full()
            .min_w_0()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .children(cfg.title.map(|t| self.title(12.5, t).truncate())),
            )
            .child(export_btn);
        let height = px(f32::from(cfg.height.unwrap_or(DEFAULT_CHART_HEIGHT_PX)));
        let id = format!("widget-chart-{key}");
        self.panel()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id)
            .p(px(12.0))
            .gap(px(8.0))
            .child(header)
            .child(div().w_full().min_w_0().h(height).child(plot))
            .when(cfg.shows_legend && !legend.is_empty(), |chart| {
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

    pub(super) fn palette_color(&self, place: usize) -> Hsla {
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

    fn single_bars(&self, series: &ChartSeries, base_color: Hsla, key: &str) -> AnyElement {
        let bars: Vec<SingleBar> = series
            .data
            .iter()
            .map(|pt| {
                let color = pt
                    .tone
                    .filter(|t| *t != WidgetTone::Neutral)
                    .map_or(base_color, |t| self.tone_color(t));
                SingleBar {
                    point: pt.clone(),
                    color,
                }
            })
            .collect();
        BarChart::new(bars)
            .id(SharedString::from(format!("widget-bar-{key}")))
            .band(|bar| bar.point.label.clone())
            .value(|bar| bar.point.value)
            .fill(|bar, _, _, _| bar.color)
            .name(series.name.clone())
            .value_axis(true)
            .grid(true)
            .corner_radii(Corners::all(px(3.0)))
            .appear(false)
            .into_any_element()
    }

    fn multi_bars(&self, filled: &[(&ChartSeries, Hsla)], mode: BarMode, key: &str) -> AnyElement {
        let groups: Vec<MultiBarGroup> = rows_by_label(filled)
            .into_iter()
            .map(|(label, values)| MultiBarGroup {
                label: label.into(),
                values,
            })
            .collect();
        let names = filled.iter().map(|(s, _)| s.name.clone().into()).collect();
        let colors = filled.iter().map(|(_, c)| *c).collect();
        GroupedBarPlot::new(
            SharedString::from(format!("widget-gbar-{key}")),
            groups,
            names,
            colors,
            mode,
        )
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
        filled
            .iter()
            .enumerate()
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

    fn pie(
        &self,
        series: &ChartSeries,
        inner_radius: f32,
        center_label: Option<&str>,
        key: &str,
    ) -> Option<(AnyElement, Legend)> {
        let slices: Vec<_> = series
            .data
            .iter()
            .filter(|point| point.value > 0.0)
            .enumerate()
            .map(|(place, point)| (point.clone(), self.palette_color(place)))
            .collect();
        let total: f64 = slices.iter().map(|(point, _)| point.value).sum();
        if slices.is_empty() || total <= 0.0 {
            return None;
        }
        let legend = slices
            .iter()
            .map(|(point, color)| {
                let share = point.value / total * 100.0;
                (*color, format!("{} ({share:.1}%)", point.label))
            })
            .collect();
        let pie = PieChart::new(slices)
            .id(SharedString::from(format!("widget-pie-{key}")))
            .value(|(point, _)| point.value as f32)
            .color(|(_, color)| *color)
            .inner_radius_ratio(inner_radius)
            .pad_angle(if inner_radius > 0.05 { 0.03 } else { 0.015 })
            .tooltip_name(|(point, _)| point.label.clone().into())
            .appear(false);
        if inner_radius < 0.38 || center_label.is_none() {
            return Some((pie.into_any_element(), legend));
        }
        let sub = center_label.unwrap_or("Total").to_owned();
        let total_str = format_compact_number(total, Some(1));
        let wrapped = div().relative().size_full().child(pie).child(
            v_flex()
                .absolute()
                .inset_0()
                .items_center()
                .justify_center()
                .child(words(15.0, self.p.text_primary, total_str).font_weight(FontWeight::BOLD))
                .child(words(10.5, self.p.text_muted, sub)),
        );
        Some((wrapped.into_any_element(), legend))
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

pub(super) fn rows_by_label(filled: &[(&ChartSeries, Hsla)]) -> Vec<(String, Vec<f64>)> {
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
