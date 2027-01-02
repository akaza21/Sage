use std::sync::Arc;

use gpui::{AnyElement, Corners, Div, FontWeight, Hsla, SharedString, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::chart::{BarChart, PieChart};
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use sage_core::widget_spec::{
    BarMode, ChartKind, ChartPoint, ChartSeries, DEFAULT_CHART_HEIGHT_PX, WidgetTone,
};

use super::chart_cache::CachedChartSnapshot;
use super::export::{ChartExportSpec, export_chart_png_shared, supports_png_export};
use super::grouped_bar::{GroupedBarPlot, widget_palette_color};
use super::line_area::MultiLineAreaPlot;
use super::nodes::{ChartSpecRef, Painter};
use super::state::{ChartQuery, format_compact_number};
use sage_gpui_core::ui::{tinted_icon, words};

type Legend = Vec<(Hsla, SharedString)>;

struct SingleBar {
    point: ChartPoint,
    color: Hsla,
}

impl Painter<'_> {
    pub(super) fn chart(&self, cfg: ChartSpecRef<'_>, path: &str) -> AnyElement {
        let key = format!("{}-{path}", self.artifact_id);
        let snap = self.local.read(self.cx).cached_chart_snapshot(
            &ChartQuery {
                path,
                kind: cfg.kind,
                series: cfg.series,
                filter_key: cfg.filter_key,
                toggle_key: cfg.toggle_series_key,
                scale_key: cfg.scale_key,
                min_value_key: cfg.min_value_key,
            },
            &self.p,
        );
        let legend: Legend = snap
            .series_colors
            .iter()
            .copied()
            .zip(snap.series_names.iter().cloned())
            .collect();
        let inner_radius = cfg.inner_radius.unwrap_or(0.52).clamp(0.0, 0.85);
        let title_text = cfg.title.unwrap_or("Chart");
        let empty = |reason| {
            let empty_el = self.empty_chart(cfg.title.map(|t| self.title(12.5, t)), reason, &key);
            self.wrap_block(
                "Chart",
                path,
                title_text.to_owned(),
                title_text.to_owned(),
                false,
                empty_el,
            )
        };
        let (plot, legend) = match (cfg.kind, snap.plot_data.series.as_ref()) {
            (_, []) => return empty("No data points to display."),
            (ChartKind::Bar, [series]) => (
                self.single_bars(series, snap.series_colors[0], &key),
                legend,
            ),
            (ChartKind::Bar, _) => (self.multi_bars(&snap, cfg.bar_mode, &key), legend),
            (ChartKind::Line | ChartKind::Area, _) => {
                (self.areas(cfg.kind == ChartKind::Area, &snap, &key), legend)
            }
            (ChartKind::Pie, [series, ..]) => {
                match self.pie(series, inner_radius, cfg.center_label, &key) {
                    Some(pie) => pie,
                    None => return empty("Pie chart requires at least one positive value."),
                }
            }
            (ChartKind::Radar, _) => (self.radar(&snap, &key), legend),
            (ChartKind::Candlestick, [series, ..]) => match self.candlestick(series, &key) {
                Some(el) => (el, legend),
                None => return empty("Candlestick chart requires open/high/low/close values."),
            },
            (ChartKind::Sankey, _) => match snap.sankey.as_ref() {
                Some(data) => (self.sankey(Arc::clone(data), &key), Vec::new()),
                None => return empty("Sankey chart requires links with positive values."),
            },
        };
        let export_btn = supports_png_export(cfg.kind).then(|| {
            let export_snap = Arc::clone(&snap);
            let export_title = title_text.to_owned();
            let (kind, bar_mode, state, p) = (cfg.kind, cfg.bar_mode, self.state.clone(), self.p);
            Button::new(SharedString::from(format!("widget-chart-png-{key}")))
                .xsmall()
                .ghost()
                .label("PNG")
                .tooltip("Export chart as PNG")
                .on_click(move |_, window, cx| {
                    export_chart_png_shared(
                        ChartExportSpec {
                            kind,
                            bar_mode,
                            inner_radius,
                            title: &export_title,
                            palette: p,
                        },
                        &export_snap.plot_data,
                        &export_snap.series_colors,
                        state.clone(),
                        window,
                        cx,
                    );
                })
        });
        let comment_bar =
            self.inline_comment_bar("Chart", path, title_text.to_owned(), title_text.to_owned());
        let header = h_flex()
            .w_full()
            .min_w_0()
            .justify_between()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .children(cfg.title.map(|t| self.title(12.5, t).truncate())),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(4.0))
                    .children(comment_bar)
                    .children(export_btn),
            );
        let height = px(f32::from(cfg.height.unwrap_or(DEFAULT_CHART_HEIGHT_PX)));
        let id = format!("widget-chart-{key}");
        let card = self
            .panel()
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
            });
        self.wrap_block(
            "Chart",
            path,
            title_text.to_owned(),
            title_text.to_owned(),
            true,
            card,
        )
    }

    pub(super) fn palette_color(&self, place: usize) -> Hsla {
        widget_palette_color(&self.p, place)
    }

    fn single_bars(&self, series: &ChartSeries, base_color: Hsla, key: &str) -> AnyElement {
        let mut bars: Vec<SingleBar> = Vec::new();
        for pt in &series.data {
            if !pt.value.is_finite() {
                continue;
            }
            if let Some(existing) = bars.iter_mut().find(|b| b.point.label == pt.label) {
                existing.point.value += pt.value;
                continue;
            }
            let color = pt
                .tone
                .filter(|t| *t != WidgetTone::Neutral)
                .map_or(base_color, |t| self.tone_color(t));
            bars.push(SingleBar {
                point: pt.clone(),
                color,
            });
        }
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

    fn multi_bars(&self, snap: &CachedChartSnapshot, mode: BarMode, key: &str) -> AnyElement {
        GroupedBarPlot::new(
            SharedString::from(format!("widget-gbar-{key}")),
            Arc::clone(&snap.multi_bar_groups),
            Arc::clone(&snap.series_names),
            Arc::clone(&snap.series_colors),
            mode,
        )
        .into_any_element()
    }

    fn areas(&self, is_filled: bool, snap: &CachedChartSnapshot, key: &str) -> AnyElement {
        let shade = if self.p.is_dark { 0.24 } else { 0.18 };
        MultiLineAreaPlot::new(
            SharedString::from(format!("widget-area-{key}")),
            Arc::clone(&snap.line_area_rows),
            Arc::clone(&snap.series_names),
            Arc::clone(&snap.series_colors),
            is_filled,
            shade,
        )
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
                (
                    *color,
                    SharedString::from(format!("{} ({share:.1}%)", point.label)),
                )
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

fn swatch(color: Hsla) -> Div {
    div().size(px(8.0)).rounded(px(2.0)).bg(color)
}
