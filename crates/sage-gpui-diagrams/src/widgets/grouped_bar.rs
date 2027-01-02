//! Native GPU grouped and stacked multi-series bar plot built directly on `gpui_component::plot`
//! (`gpui_base::plot`), shared between Tier 1 Widgets v2 and CSV Quick Charts.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, Corners, ElementId, Hsla, IntoElement, Pixels, Point, SharedString,
    Size, TextAlign, Window, point, px, rgb,
};
use gpui_component::ActiveTheme as _;
use gpui_component::plot::label::{TEXT_GAP, TEXT_SIZE, Text, measure_text_width};
use gpui_component::plot::scale::{Scale as _, ScaleBand, ScaleLinear};
use gpui_component::plot::shape::{Bar, BarAlignment};
use gpui_component::plot::tooltip::{CrossLine, Tooltip, TooltipState};
use gpui_component::plot::{AxisText, Grid, Plot, PlotAxis, PlotElement, PlotLabel, axis_gutter};
use sage_core::widget_spec::BarMode;

use super::state::format_compact_number;
use sage_gpui_core::theme::SagePalette;

const TOP_PAD: f32 = 10.0;
const VALUE_TICKS: usize = 5;
const MIN_VALUE_GAP: f32 = 34.0;
const SUB_BAR_GAP: f32 = 2.0;

pub(crate) fn widget_palette_color(p: &SagePalette, place: usize) -> Hsla {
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

#[derive(Clone)]
pub(crate) struct MultiBarGroup {
    pub(crate) label: SharedString,
    pub(crate) values: Vec<Option<f64>>,
}

pub(crate) struct GroupedBarPlot {
    id: ElementId,
    groups: Arc<[MultiBarGroup]>,
    series_names: Arc<[SharedString]>,
    series_colors: Arc<[Hsla]>,
    mode: BarMode,
    domain: (f64, f64),
    tick_labels: Vec<SharedString>,
    y_gap: f32,
}

impl GroupedBarPlot {
    pub(crate) fn new(
        id: impl Into<ElementId>,
        groups: Arc<[MultiBarGroup]>,
        series_names: Arc<[SharedString]>,
        series_colors: Arc<[Hsla]>,
        mode: BarMode,
    ) -> Self {
        let domain = compute_bar_domain(&groups, mode);
        let tick_labels = (0..VALUE_TICKS)
            .map(|i| {
                let v = domain.1 - (domain.1 - domain.0) * (i as f64 / (VALUE_TICKS - 1) as f64);
                format_compact_number(v, Some(1)).into()
            })
            .collect();
        Self {
            id: id.into(),
            groups,
            series_names,
            series_colors,
            mode,
            domain,
            tick_labels,
            y_gap: MIN_VALUE_GAP,
        }
    }

    fn plot_area(&self, bounds: Bounds<Pixels>) -> (f32, f32, f32) {
        let x_gutter = axis_gutter(px(TEXT_SIZE));
        let left = self.y_gap;
        let width = (bounds.size.width.as_f32() - left).max(16.0);
        let height = (bounds.size.height.as_f32() - x_gutter).max(16.0);
        (left, width, height)
    }

    fn scales(&self, width: f32, height: f32) -> (ScaleBand<SharedString>, ScaleLinear<f64>) {
        let labels: Vec<SharedString> = self.groups.iter().map(|g| g.label.clone()).collect();
        let x = ScaleBand::new(labels, [0.0, width])
            .padding_inner(0.28)
            .padding_outer(0.16);
        let (lo, hi) = self.domain;
        let y = ScaleLinear::new(vec![lo, hi], [height, TOP_PAD]);
        (x, y)
    }
}

fn compute_bar_domain(groups: &[MultiBarGroup], mode: BarMode) -> (f64, f64) {
    let (mut lo, mut hi) = (0.0_f64, 0.0_f64);
    for g in groups {
        match mode {
            BarMode::Grouped => {
                for &v in g.values.iter().flatten() {
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
            BarMode::Stacked => {
                let pos: f64 = g
                    .values
                    .iter()
                    .copied()
                    .flatten()
                    .filter(|&v| v > 0.0)
                    .sum();
                let neg: f64 = g
                    .values
                    .iter()
                    .copied()
                    .flatten()
                    .filter(|&v| v < 0.0)
                    .sum();
                lo = lo.min(neg);
                hi = hi.max(pos);
            }
        }
    }
    if (hi - lo).abs() < f64::EPSILON {
        hi = 1.0;
    }
    (lo, hi)
}

impl IntoElement for GroupedBarPlot {
    type Element = PlotElement<Self>;

    fn into_element(self) -> Self::Element {
        PlotElement::new(self)
    }
}

struct BarRect {
    x: f32,
    base: f32,
    end: f32,
    color: Hsla,
}

impl Plot for GroupedBarPlot {
    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn prepaint(
        &mut self,
        _bounds: Bounds<Pixels>,
        window: &mut Window,
        _cx: &mut App,
    ) -> Vec<AnyElement> {
        self.y_gap = self
            .tick_labels
            .iter()
            .map(|lbl| measure_text_width(lbl, px(TEXT_SIZE), window) + TEXT_GAP * 2.0)
            .fold(MIN_VALUE_GAP, f32::max);
        Vec::new()
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        if self.groups.is_empty() || self.series_names.is_empty() {
            return;
        }
        let (left, width, height) = self.plot_area(bounds);
        let plot_bounds = Bounds {
            origin: bounds.origin + point(px(left), px(0.0)),
            size: Size::new(px(width), px(height)),
        };
        let (x, y) = self.scales(width, height);
        let zero = y.tick(&0.0).unwrap_or(height);

        let y_ticks: Vec<f32> = (0..VALUE_TICKS)
            .map(|i| TOP_PAD + (height - TOP_PAD) * (i as f32 / (VALUE_TICKS - 1) as f32))
            .collect();
        Grid::new()
            .y(y_ticks[..y_ticks.len() - 1].iter().map(|&v| px(v)))
            .stroke(cx.theme().chart_grid)
            .dash_array(&[px(4.0), px(2.0)])
            .paint(&plot_bounds, window);

        let y_color = cx.theme().muted_foreground;
        let y_labels: Vec<Text> = y_ticks
            .iter()
            .zip(self.tick_labels.iter().cloned())
            .map(|(&ty, lbl)| {
                let top = (ty - TEXT_SIZE * 0.5).clamp(0.0, (height - TEXT_SIZE).max(0.0));
                Text::new(lbl, point(left - TEXT_GAP * 2.0, top), y_color).align(TextAlign::Right)
            })
            .collect();
        PlotLabel::new(y_labels).paint(&bounds, window, cx);

        let bw = x.band_width();
        let series_len = self.series_names.len().max(1);
        let (sub_w, rects) = match self.mode {
            BarMode::Grouped => {
                let gaps = SUB_BAR_GAP * (series_len.saturating_sub(1)) as f32;
                let sub_w = ((bw - gaps) / series_len as f32).clamp(2.0, 28.0);
                let total_w = sub_w * series_len as f32 + gaps;
                let offset = (bw - total_w) * 0.5;
                let mut rects = Vec::with_capacity(self.groups.len() * series_len);
                for g in self.groups.iter() {
                    let Some(gx) = x.tick(&g.label) else { continue };
                    for (si, val) in g.values.iter().enumerate() {
                        let Some(val) = val else { continue };
                        let Some(end) = y.tick(val) else { continue };
                        let sx = gx + offset + si as f32 * (sub_w + SUB_BAR_GAP);
                        rects.push(BarRect {
                            x: sx,
                            base: zero,
                            end,
                            color: self.series_colors[si % self.series_colors.len()],
                        });
                    }
                }
                (sub_w, rects)
            }
            BarMode::Stacked => {
                let bar_w = bw.clamp(4.0, 36.0);
                let offset = (bw - bar_w) * 0.5;
                let mut rects = Vec::with_capacity(self.groups.len() * series_len);
                for g in self.groups.iter() {
                    let Some(gx) = x.tick(&g.label) else { continue };
                    let (mut pos_acc, mut neg_acc) = (0.0_f64, 0.0_f64);
                    for (si, val) in g.values.iter().enumerate() {
                        let Some(val) = *val else { continue };
                        let (lo_v, hi_v) = if val >= 0.0 {
                            let start = pos_acc;
                            pos_acc += val;
                            (start, pos_acc)
                        } else {
                            let start = neg_acc;
                            neg_acc += val;
                            (start, neg_acc)
                        };
                        let (Some(b), Some(e)) = (y.tick(&lo_v), y.tick(&hi_v)) else {
                            continue;
                        };
                        rects.push(BarRect {
                            x: gx + offset,
                            base: b,
                            end: e,
                            color: self.series_colors[si % self.series_colors.len()],
                        });
                    }
                }
                (bar_w, rects)
            }
        };

        Bar::new()
            .data(rects)
            .alignment(BarAlignment::Bottom)
            .band_width(sub_w)
            .cross(|r| Some(r.x))
            .base(|r| r.base)
            .value(|r| Some(r.end))
            .fill(|r, _, _| r.color)
            .corner_radii(Corners::all(px(2.5)))
            .paint(&plot_bounds, window, cx);

        let stride = (self.groups.len() / 8).max(1);
        let x_labels: Vec<AxisText> = self
            .groups
            .iter()
            .enumerate()
            .filter(|(i, _)| i.is_multiple_of(stride))
            .filter_map(|(_, g)| {
                let tick = x.tick(&g.label)?;
                Some(
                    AxisText::new(g.label.clone(), px(tick + bw * 0.5), y_color)
                        .align(TextAlign::Center),
                )
            })
            .collect();
        PlotAxis::new()
            .x(px(height))
            .x_label(x_labels)
            .stroke(cx.theme().border)
            .paint(&plot_bounds, window, cx);
    }

    fn tooltip_state(
        &self,
        position: Point<Pixels>,
        bounds: Bounds<Pixels>,
        _cx: &App,
    ) -> Option<TooltipState> {
        let (left, width, height) = self.plot_area(bounds);
        let px_x = position.x.as_f32() - left;
        let px_y = position.y.as_f32();
        if px_x < 0.0 || px_x > width || px_y < 0.0 || px_y > height || self.groups.is_empty() {
            return None;
        }
        let (x, _) = self.scales(width, height);
        let bw = x.band_width();
        let (idx, center) = self
            .groups
            .iter()
            .enumerate()
            .filter_map(|(i, g)| Some((i, x.tick(&g.label)? + bw * 0.5)))
            .min_by(|a, b| (a.1 - px_x).abs().total_cmp(&(b.1 - px_x).abs()))?;
        Some(TooltipState::new(
            idx,
            point(px(left + center), position.y),
            Vec::new(),
        ))
    }

    fn tooltip(
        &self,
        state: &TooltipState,
        cursor: Point<Pixels>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let group = self.groups.get(state.index)?;
        let (_, width, height) = self.plot_area(bounds);
        let (x, _) = self.scales(width, height);
        let bw = x.band_width().max(12.0);
        let mut tip = Tooltip::new(cursor, bounds.size)
            .title(group.label.clone())
            .cross_line(
                CrossLine::new(state.cross_line)
                    .band(px(bw))
                    .span(TOP_PAD, (height - TOP_PAD).max(1.0)),
            );
        for (si, name) in self.series_names.iter().enumerate() {
            let Some(val) = group.values.get(si).copied().flatten() else {
                continue;
            };
            let color = self.series_colors[si % self.series_colors.len()];
            tip = tip.row(color, name.clone(), format_compact_number(val, Some(2)));
        }
        if self.mode == BarMode::Stacked && self.series_names.len() > 1 {
            let total: f64 = group.values.iter().copied().flatten().sum();
            tip = tip.row(
                cx.theme().foreground,
                "Total",
                format_compact_number(total, Some(2)),
            );
        }
        Some(tip.into_any_element())
    }
}
