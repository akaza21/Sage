//! Native GPUI Radar, Candlestick, and Sankey chart builders for Tier 1 Widgets v2.

use std::collections::HashMap;

use gpui::{AnyElement, Hsla, SharedString, prelude::*, px};
use gpui_component::chart::{CandlestickChart, RadarChart, SankeyChart};
use gpui_component::plot::shape::SankeyLink;
use sage_core::widget_spec::ChartSeries;

use super::charts::rows_by_label;
use super::nodes::Painter;
use super::state::format_compact_number;

#[derive(Clone)]
struct Candle {
    label: String,
    open: f64,
    high: f64,
    low: f64,
    close: f64,
}

impl Painter<'_> {
    pub(super) fn radar(&self, filled: &[(&ChartSeries, Hsla)], key: &str) -> AnyElement {
        let rows = rows_by_label(filled);
        let shade = if self.p.is_dark { 0.28 } else { 0.20 };
        let chart = RadarChart::new(rows)
            .id(SharedString::from(format!("widget-radar-{key}")))
            .label(|(label, _)| label.clone())
            .label_color(self.p.text_muted)
            .grid(true)
            .dot()
            .appear(false);
        filled
            .iter()
            .enumerate()
            .fold(chart, |chart, (place, (series, color))| {
                chart
                    .value(move |(_, values)| values[place])
                    .stroke(*color)
                    .fill(color.opacity(shade))
                    .name(series.name.clone())
            })
            .into_any_element()
    }

    pub(super) fn candlestick(&self, series: &ChartSeries, key: &str) -> Option<AnyElement> {
        let candles: Vec<Candle> = series
            .data
            .iter()
            .filter_map(|pt| {
                Some(Candle {
                    label: pt.label.clone(),
                    open: pt.open?,
                    high: pt.high?,
                    low: pt.low?,
                    close: pt.close?,
                })
            })
            .collect();
        (!candles.is_empty()).then(|| {
            CandlestickChart::new(candles)
                .id(SharedString::from(format!("widget-candle-{key}")))
                .x(|c| c.label.clone())
                .open(|c| c.open)
                .high(|c| c.high)
                .low(|c| c.low)
                .close(|c| c.close)
                .bullish(self.p.success)
                .bearish(self.p.danger)
                .grid(true)
                .appear(false)
                .into_any_element()
        })
    }

    pub(super) fn sankey(&self, series: &ChartSeries, key: &str) -> Option<AnyElement> {
        let mut nodes: Vec<(String, Hsla)> = Vec::new();
        let mut index_of: HashMap<String, usize> = HashMap::new();
        let mut links: Vec<SankeyLink> = Vec::new();
        let mut intern = |name: &str| -> usize {
            if let Some(&idx) = index_of.get(name) {
                return idx;
            }
            let idx = nodes.len();
            let color = self.palette_color(idx);
            nodes.push((name.to_owned(), color));
            index_of.insert(name.to_owned(), idx);
            idx
        };
        for pt in &series.data {
            let Some(target) = pt.target.as_deref() else {
                continue;
            };
            if pt.value <= 0.0 || target == pt.label {
                continue;
            }
            let src = intern(&pt.label);
            let dst = intern(target);
            links.push(SankeyLink::new(src, dst, pt.value));
        }
        (!links.is_empty()).then(|| {
            SankeyChart::new(nodes, links)
                .id(SharedString::from(format!("widget-sankey-{key}")))
                .node_color(|(_, color)| *color)
                .node_label(|(name, _)| name.clone().into())
                .value_label(|_, v| format_compact_number(v, Some(1)).into())
                .tooltip_name(|(name, _)| name.clone().into())
                .node_corner_radius(px(3.0))
                .appear(false)
                .into_any_element()
        })
    }
}
