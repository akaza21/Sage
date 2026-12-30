//! Native GPUI Radar, Candlestick, and Sankey chart builders for Tier 1 Widgets v2.

use std::collections::HashMap;

use gpui::{
    AnyElement, App, Bounds, Corners, ElementId, Hsla, IntoElement, Pixels, SharedString,
    TextAlign, Window, fill, linear_color_stop, linear_gradient, point, prelude::*, px,
};
use gpui_component::chart::{CandlestickChart, RadarChart};
use gpui_component::plot::label::{TEXT_GAP, TEXT_SIZE, Text};
use gpui_component::plot::shape::{Sankey, SankeyLink, sankey_link_path};
use gpui_component::plot::{Plot, PlotElement, PlotLabel, origin_point};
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
            SankeyPlot {
                id: SharedString::from(format!("widget-sankey-{key}")).into(),
                nodes,
                links,
                label_color: self.p.text_secondary,
                value_color: self.p.text_muted,
                link_opacity: if self.p.is_dark { 0.44 } else { 0.36 },
            }
            .into_any_element()
        })
    }
}

/// Native GPUI Sankey plot using `gpui_base::plot::shape::Sankey`.
/// Renders ribbons at `bounds.origin` (working around `gpui_component::chart::SankeyChart`
/// passing `Point::default()` to `sankey_link_path`).
struct SankeyPlot {
    id: ElementId,
    nodes: Vec<(String, Hsla)>,
    links: Vec<SankeyLink>,
    label_color: Hsla,
    value_color: Hsla,
    link_opacity: f32,
}

impl IntoElement for SankeyPlot {
    type Element = PlotElement<Self>;

    fn into_element(self) -> Self::Element {
        PlotElement::new(self)
    }
}

impl Plot for SankeyPlot {
    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let w = bounds.size.width.as_f32();
        let h = bounds.size.height.as_f32();
        if w < 60.0 || h < 40.0 || self.nodes.is_empty() || self.links.is_empty() {
            return;
        }
        let side = (w * 0.22).clamp(52.0, 84.0);
        let top = TEXT_SIZE * 2.0 + TEXT_GAP * 2.0;
        let Ok(graph) = Sankey::new()
            .node_width(10.0)
            .node_padding(14.0)
            .extent(
                side,
                top,
                (w - side).max(side + 40.0),
                (h - 8.0).max(top + 20.0),
            )
            .layout(self.nodes.len(), &self.links)
        else {
            return;
        };

        for link in &graph.links {
            if link.value <= 0.0 {
                continue;
            }
            let src = &graph.nodes[link.source];
            let dst = &graph.nodes[link.target];
            let Some(path) = sankey_link_path(src, dst, link, 2.0, bounds.origin) else {
                continue;
            };
            let c0 = self.nodes[link.source].1.opacity(self.link_opacity);
            let c1 = self.nodes[link.target].1.opacity(self.link_opacity);
            window.paint_path(
                path,
                linear_gradient(90.0, linear_color_stop(c0, 0.0), linear_color_stop(c1, 1.0)),
            );
        }

        let max_layer = graph.nodes.iter().map(|n| n.layer).max().unwrap_or(0);
        let mut labels = Vec::with_capacity(graph.nodes.len() * 2);
        let line_h = TEXT_SIZE + TEXT_GAP;
        for node in &graph.nodes {
            let rect = Bounds::from_corners(
                origin_point(px(node.x0), px(node.y0), bounds.origin),
                origin_point(px(node.x1), px(node.y1), bounds.origin),
            );
            let (name, color) = &self.nodes[node.index];
            window.paint_quad(fill(rect, *color).corner_radii(Corners::all(px(3.0))));
            let val: SharedString = format_compact_number(node.value, Some(1)).into();
            let mid_y = (node.y0 + node.y1) * 0.5;
            if node.layer == 0 {
                let x = (node.x0 - 6.0).max(2.0);
                labels.push(
                    Text::new(name.clone(), point(x, mid_y - line_h), self.label_color)
                        .align(TextAlign::Right),
                );
                labels.push(
                    Text::new(val, point(x, mid_y), self.value_color).align(TextAlign::Right),
                );
            } else if node.layer == max_layer {
                let x = node.x1 + 6.0;
                labels.push(
                    Text::new(name.clone(), point(x, mid_y - line_h), self.label_color)
                        .align(TextAlign::Left),
                );
                labels
                    .push(Text::new(val, point(x, mid_y), self.value_color).align(TextAlign::Left));
            } else {
                let cx_pos = (node.x0 + node.x1) * 0.5;
                let y = (node.y0 - line_h * 2.0).max(2.0);
                labels.push(
                    Text::new(val, point(cx_pos, y), self.value_color).align(TextAlign::Center),
                );
                labels.push(
                    Text::new(name.clone(), point(cx_pos, y + line_h), self.label_color)
                        .align(TextAlign::Center),
                );
            }
        }
        PlotLabel::new(labels).paint(&bounds, window, cx);
    }
}
