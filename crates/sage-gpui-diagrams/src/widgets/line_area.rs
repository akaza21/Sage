use std::collections::HashMap;

use gpui::{
    AnyElement, App, Bounds, ElementId, Hsla, IntoElement, Pixels, Point, SharedString, Size,
    TextAlign, Window, point, px, transparent_black,
};
use gpui_component::ActiveTheme as _;
use gpui_component::plot::label::{TEXT_GAP, TEXT_SIZE, Text, measure_text_width};
use gpui_component::plot::scale::{Scale as _, ScaleBand, ScaleLinear};
use gpui_component::plot::shape::{Area, Line};
use gpui_component::plot::tooltip::{CrossLine, Tooltip, TooltipState};
use gpui_component::plot::{
    AxisText, Curve, Grid, Plot, PlotAxis, PlotElement, PlotLabel, axis_gutter,
};
use sage_core::widget_spec::ChartSeries;

use super::state::format_compact_number;

const TOP_PAD: f32 = 10.0;
const VALUE_TICKS: usize = 5;
const MIN_VALUE_GAP: f32 = 34.0;

pub fn align_series_rows(series: &[&ChartSeries]) -> Vec<(String, Vec<Option<f64>>)> {
    align_series_rows_ordered(series, &[])
}

pub fn align_series_rows_ordered(
    series: &[&ChartSeries],
    ordered_labels: &[String],
) -> Vec<(String, Vec<Option<f64>>)> {
    let count = series.len();
    let mut rows: Vec<(String, Vec<Option<f64>>)> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    for lbl in ordered_labels {
        if !places.contains_key(lbl) {
            places.insert(lbl.clone(), rows.len());
            rows.push((lbl.clone(), vec![None; count]));
        }
    }
    let shift_insert = |rows: &mut Vec<(String, Vec<Option<f64>>)>,
                        places: &mut HashMap<String, usize>,
                        at: usize,
                        items: &[(&str, f64)],
                        col: usize| {
        let delta = items.len();
        for v in places.values_mut() {
            if *v >= at {
                *v += delta;
            }
        }
        for (offset, &(lbl, val)) in items.iter().enumerate() {
            let mut vals = vec![None; count];
            vals[col] = Some(val);
            rows.insert(at + offset, (lbl.to_owned(), vals));
            places.insert(lbl.to_owned(), at + offset);
        }
    };
    for (col, s) in series.iter().enumerate() {
        let mut prev_pos: Option<usize> = None;
        let mut leading: Vec<(&str, f64)> = Vec::new();
        for pt in &s.data {
            if !pt.value.is_finite() {
                continue;
            }
            if let Some(&existing) = places.get(&pt.label) {
                let mut pos = existing;
                if !leading.is_empty() {
                    let count_in = leading.len();
                    shift_insert(&mut rows, &mut places, pos, &leading, col);
                    leading.clear();
                    pos += count_in;
                }
                let cell = &mut rows[pos].1[col];
                *cell = Some(cell.unwrap_or(0.0) + pt.value);
                prev_pos = Some(pos);
            } else if let Some(prev) = prev_pos {
                let insert_at = (prev + 1).min(rows.len());
                shift_insert(
                    &mut rows,
                    &mut places,
                    insert_at,
                    &[(pt.label.as_str(), pt.value)],
                    col,
                );
                prev_pos = Some(insert_at);
            } else if let Some(slot) = leading.iter_mut().find(|(lbl, _)| *lbl == pt.label) {
                slot.1 += pt.value;
            } else {
                leading.push((pt.label.as_str(), pt.value));
            }
        }
        if !leading.is_empty() {
            let end = rows.len();
            shift_insert(&mut rows, &mut places, end, &leading, col);
        }
    }
    rows
}

pub(crate) fn contiguous_runs(points: &[(usize, Option<f64>)]) -> Vec<Vec<(usize, f64)>> {
    let mut runs: Vec<Vec<(usize, f64)>> = Vec::new();
    let mut cur: Vec<(usize, f64)> = Vec::new();
    for &(idx, val) in points {
        match val {
            Some(v) => cur.push((idx, v)),
            None if !cur.is_empty() => runs.push(std::mem::take(&mut cur)),
            None => {}
        }
    }
    if !cur.is_empty() {
        runs.push(cur);
    }
    runs
}

pub fn line_area_domain(rows: &[(String, Vec<Option<f64>>)], filled: bool) -> (f64, f64) {
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for (_, vals) in rows {
        for &v in vals.iter().flatten() {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    if !lo.is_finite() || !hi.is_finite() {
        return (0.0, 1.0);
    }
    if filled {
        lo = lo.min(0.0);
        hi = hi.max(0.0);
    }
    if (hi - lo).abs() < f64::EPSILON {
        hi = lo + 1.0;
    }
    (lo, hi)
}

pub(crate) fn line_area_domain_shared(
    rows: &[(SharedString, Vec<Option<f64>>)],
    filled: bool,
) -> (f64, f64) {
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for (_, vals) in rows {
        for &v in vals.iter().flatten() {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    if !lo.is_finite() || !hi.is_finite() {
        return (0.0, 1.0);
    }
    if filled {
        lo = lo.min(0.0);
        hi = hi.max(0.0);
    }
    if (hi - lo).abs() < f64::EPSILON {
        hi = lo + 1.0;
    }
    (lo, hi)
}

pub(crate) struct MultiLineAreaPlot {
    id: ElementId,
    rows: std::sync::Arc<[(SharedString, Vec<Option<f64>>)]>,
    series_names: std::sync::Arc<[SharedString]>,
    series_colors: std::sync::Arc<[Hsla]>,
    filled: bool,
    fill_opacity: f32,
    y_gap: f32,
    domain: (f64, f64),
    tick_labels: Vec<SharedString>,
}

impl MultiLineAreaPlot {
    pub(crate) fn new(
        id: impl Into<ElementId>,
        rows: std::sync::Arc<[(SharedString, Vec<Option<f64>>)]>,
        series_names: std::sync::Arc<[SharedString]>,
        series_colors: std::sync::Arc<[Hsla]>,
        filled: bool,
        fill_opacity: f32,
    ) -> Self {
        let domain = line_area_domain_shared(&rows, filled);
        let tick_labels = (0..VALUE_TICKS)
            .map(|i| {
                let v = domain.1 - (domain.1 - domain.0) * (i as f64 / (VALUE_TICKS - 1) as f64);
                format_compact_number(v, Some(1)).into()
            })
            .collect();
        Self {
            id: id.into(),
            rows,
            series_names,
            series_colors,
            filled,
            fill_opacity,
            y_gap: MIN_VALUE_GAP,
            domain,
            tick_labels,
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
        let labels: Vec<SharedString> = self.rows.iter().map(|(l, _)| l.clone()).collect();
        let x = ScaleBand::new(labels, [0.0, width])
            .padding_inner(0.1)
            .padding_outer(0.1);
        let (lo, hi) = self.domain;
        let y = ScaleLinear::new(vec![lo, hi], [height, TOP_PAD]);
        (x, y)
    }
}

impl IntoElement for MultiLineAreaPlot {
    type Element = PlotElement<Self>;

    fn into_element(self) -> Self::Element {
        PlotElement::new(self)
    }
}

impl Plot for MultiLineAreaPlot {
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
        if self.rows.is_empty() || self.series_names.is_empty() {
            return;
        }
        let (left, width, height) = self.plot_area(bounds);
        let plot_bounds = Bounds {
            origin: bounds.origin + point(px(left), px(0.0)),
            size: Size::new(px(width), px(height)),
        };
        let (x, y) = self.scales(width, height);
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

        let half_band = x.band_width() * 0.5;
        let zero_y = y.tick(&0.0).unwrap_or(height);
        for si in 0..self.series_names.len() {
            let color = self.series_colors[si % self.series_colors.len()];
            let indexed: Vec<(usize, Option<f64>)> = self
                .rows
                .iter()
                .enumerate()
                .map(|(i, (_, vals))| (i, vals.get(si).copied().flatten()))
                .collect();
            for run in contiguous_runs(&indexed) {
                let pts: Vec<(f32, f32)> = run
                    .into_iter()
                    .filter_map(|(i, v)| {
                        let px_x = x.tick(&self.rows[i].0)? + half_band;
                        let px_y = y.tick(&v)?;
                        Some((px_x, px_y))
                    })
                    .collect();
                if self.filled && pts.len() >= 2 {
                    Area::new()
                        .data(pts.clone())
                        .x(|(px_x, _)| Some(*px_x))
                        .y0(zero_y)
                        .y1(|(_, px_y)| Some(*px_y))
                        .curve(Curve::Natural)
                        .fill(color.opacity(self.fill_opacity))
                        .stroke(transparent_black())
                        .paint(&plot_bounds, window);
                }
                Line::new()
                    .data(pts)
                    .x(|(px_x, _)| Some(*px_x))
                    .y(|(_, px_y)| Some(*px_y))
                    .curve(Curve::Natural)
                    .stroke(color)
                    .stroke_width(px(1.75))
                    .dot()
                    .dot_size(px(5.0))
                    .dot_fill(color)
                    .paint(&plot_bounds, window);
            }
        }

        let stride = (self.rows.len() / 8).max(1);
        let x_labels: Vec<AxisText> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(i, _)| i.is_multiple_of(stride))
            .filter_map(|(_, (lbl, _))| {
                let tick = x.tick(lbl)?;
                Some(
                    AxisText::new(lbl.clone(), px(tick + half_band), y_color)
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
        if px_x < 0.0 || px_x > width || px_y < 0.0 || px_y > height || self.rows.is_empty() {
            return None;
        }
        let (x, _) = self.scales(width, height);
        let half_band = x.band_width() * 0.5;
        let (idx, center) = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, (lbl, _))| Some((i, x.tick(lbl)? + half_band)))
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
        _cx: &mut App,
    ) -> Option<AnyElement> {
        let (label, values) = self.rows.get(state.index)?;
        let (_, _, height) = self.plot_area(bounds);
        let mut tip = Tooltip::new(cursor, bounds.size)
            .title(label.clone())
            .cross_line(
                CrossLine::new(state.cross_line).span(TOP_PAD, (height - TOP_PAD).max(1.0)),
            );
        for (si, name) in self.series_names.iter().enumerate() {
            let Some(val) = values.get(si).copied().flatten() else {
                continue;
            };
            let color = self.series_colors[si % self.series_colors.len()];
            tip = tip.row(color, name.clone(), format_compact_number(val, Some(2)));
        }
        Some(tip.into_any_element())
    }
}
