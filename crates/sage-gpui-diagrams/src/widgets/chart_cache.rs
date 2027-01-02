//! Immutable `Arc`-backed chart and Sankey layout snapshots shared across render, hover, and export (`#1392`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gpui::{Hsla, SharedString};
use gpui_component::plot::label::{TEXT_GAP, TEXT_SIZE};
use gpui_component::plot::shape::{Sankey, SankeyGraph, SankeyLink};
use sage_core::sync::lock;
use sage_core::widget_spec::{ChartKind, ChartSeries, SharedPlotData, WidgetTone};

use super::grouped_bar::{MultiBarGroup, widget_palette_color};
use sage_gpui_core::theme::SagePalette;

pub const MAX_CHART_CACHE_ENTRIES: usize = 32;

type SankeyLayoutCacheEntry = ((i32, i32), f32, Arc<SankeyGraph>);

/// Cached Sankey graph geometry keyed by rounded pixel bounds `(w_px, h_px)`.
pub struct CachedSankeyData {
    pub nodes: Arc<[(SharedString, Hsla)]>,
    pub links: Arc<[SankeyLink]>,
    layout_cache: Mutex<Option<SankeyLayoutCacheEntry>>,
    layout_builds: AtomicU64,
}

impl CachedSankeyData {
    pub fn from_series(series: &ChartSeries, palette: &SagePalette) -> Option<Arc<Self>> {
        let mut nodes: Vec<(SharedString, Hsla)> = Vec::new();
        let mut index_of: HashMap<String, usize> = HashMap::new();
        let mut links: Vec<SankeyLink> = Vec::new();
        let mut intern = |name: &str| -> usize {
            if let Some(&idx) = index_of.get(name) {
                return idx;
            }
            let idx = nodes.len();
            let color = widget_palette_color(palette, idx);
            nodes.push((SharedString::from(name.to_owned()), color));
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
            Arc::new(Self {
                nodes: Arc::from(nodes),
                links: Arc::from(links),
                layout_cache: Mutex::new(None),
                layout_builds: AtomicU64::new(0),
            })
        })
    }

    /// Returns cached `(side_margin, Arc<SankeyGraph>)` for `(w, h)`, recomputing only when bounds change.
    pub fn layout_for_size(&self, w: f32, h: f32) -> Option<(f32, Arc<SankeyGraph>)> {
        if w < 60.0 || h < 40.0 || self.nodes.is_empty() || self.links.is_empty() {
            return None;
        }
        let size_key = (w.round() as i32, h.round() as i32);
        {
            let guard = lock(&self.layout_cache);
            if let Some((cached_key, side, graph)) = guard.as_ref()
                && *cached_key == size_key
            {
                return Some((*side, Arc::clone(graph)));
            }
        }
        let side = (w * 0.22).clamp(52.0, 84.0);
        let top = TEXT_SIZE * 2.0 + TEXT_GAP * 2.0;
        let graph = Sankey::new()
            .node_width(10.0)
            .node_padding(14.0)
            .extent(
                side,
                top,
                (w - side).max(side + 40.0),
                (h - 8.0).max(top + 20.0),
            )
            .layout(self.nodes.len(), &self.links)
            .ok()?;
        let shared = Arc::new(graph);
        self.layout_builds.fetch_add(1, Ordering::Relaxed);
        *lock(&self.layout_cache) = Some((size_key, side, Arc::clone(&shared)));
        Some((side, shared))
    }

    pub fn layout_build_count(&self) -> u64 {
        self.layout_builds.load(Ordering::Relaxed)
    }
}

/// Immutable, `Arc`-shared chart snapshot reused across render, hover, and lazy PNG export (`#1392`).
pub struct CachedChartSnapshot {
    pub state_hash: u64,
    pub plot_data: Arc<SharedPlotData>,
    pub series_colors: Arc<[Hsla]>,
    pub series_names: Arc<[SharedString]>,
    pub(crate) multi_bar_groups: Arc<[MultiBarGroup]>,
    pub line_area_rows: Arc<[(SharedString, Vec<Option<f64>>)]>,
    pub sankey: Option<Arc<CachedSankeyData>>,
}

impl CachedChartSnapshot {
    pub fn build(
        state_hash: u64,
        revision: u64,
        kind: ChartKind,
        filled_series: Vec<ChartSeries>,
        ordered_labels: &[String],
        palette: &SagePalette,
    ) -> Arc<Self> {
        let colors: Vec<Hsla> = filled_series
            .iter()
            .enumerate()
            .map(|(place, s)| series_color(palette, s, place))
            .collect();
        let names: Vec<SharedString> = filled_series
            .iter()
            .map(|s| SharedString::from(s.name.clone()))
            .collect();
        let sankey = (kind == ChartKind::Sankey)
            .then(|| filled_series.first())
            .flatten()
            .and_then(|first| CachedSankeyData::from_series(first, palette));
        let plot_data = Arc::new(SharedPlotData::from_series_ordered(
            revision,
            filled_series,
            ordered_labels,
        ));
        let multi_bar_groups: Arc<[MultiBarGroup]> = if kind == ChartKind::Bar {
            plot_data
                .aligned_rows
                .iter()
                .map(|row| MultiBarGroup {
                    label: SharedString::from(row.label.clone()),
                    values: row.values.clone(),
                })
                .collect()
        } else {
            Arc::from([])
        };
        let line_area_rows: Arc<[(SharedString, Vec<Option<f64>>)]> =
            if matches!(kind, ChartKind::Line | ChartKind::Area) {
                plot_data
                    .aligned_rows
                    .iter()
                    .map(|row| (SharedString::from(row.label.clone()), row.values.clone()))
                    .collect()
            } else {
                Arc::from([])
            };
        Arc::new(Self {
            state_hash,
            plot_data,
            series_colors: Arc::from(colors),
            series_names: Arc::from(names),
            multi_bar_groups,
            line_area_rows,
            sankey,
        })
    }
}

pub(crate) fn series_color(palette: &SagePalette, series: &ChartSeries, place: usize) -> Hsla {
    match series.tone.filter(|tone| *tone != WidgetTone::Neutral) {
        Some(WidgetTone::Positive) => palette.success,
        Some(WidgetTone::Negative) => palette.danger,
        Some(WidgetTone::Warning) => palette.warning,
        Some(WidgetTone::Accent) => palette.accent,
        Some(WidgetTone::Neutral) | None => widget_palette_color(palette, place),
    }
}

impl super::state::WidgetLocalState {
    pub fn cached_chart_snapshot(
        &self,
        query: &super::state::ChartQuery<'_>,
        palette: &SagePalette,
    ) -> Arc<CachedChartSnapshot> {
        let state_hash = self.chart_state_hash(query, palette);
        {
            let cache = self.chart_cache.borrow();
            if let Some(hit) = cache.get(query.path)
                && hit.state_hash == state_hash
            {
                return Arc::clone(hit);
            }
        }
        let filtered: Vec<ChartSeries> = self
            .filter_series(
                query.series,
                query.filter_key,
                query.toggle_key,
                query.scale_key,
                query.min_value_key,
            )
            .into_iter()
            .filter(|s| !s.data.is_empty())
            .collect();
        let snap = CachedChartSnapshot::build(
            state_hash,
            self.spec_rev,
            query.kind,
            filtered,
            &[],
            palette,
        );
        self.chart_builds
            .set(self.chart_builds.get().saturating_add(1));
        let mut cache = self.chart_cache.borrow_mut();
        if cache.len() >= MAX_CHART_CACHE_ENTRIES && !cache.contains_key(query.path) {
            cache.clear();
        }
        cache.insert(query.path.to_owned(), Arc::clone(&snap));
        snap
    }

    fn chart_state_hash(&self, query: &super::state::ChartQuery<'_>, palette: &SagePalette) -> u64 {
        use std::hash::{DefaultHasher, Hash as _, Hasher as _};
        let mut h = DefaultHasher::new();
        self.spec_rev.hash(&mut h);
        (query.kind as u8).hash(&mut h);
        sage_core::widget_spec::chart_series_fingerprint(query.series).hash(&mut h);
        self.active_filter(query.filter_key).hash(&mut h);
        query.filter_key.is_some().hash(&mut h);
        self.active_toggle(query.toggle_key).hash(&mut h);
        self.active_scale(query.scale_key).to_bits().hash(&mut h);
        self.active_min(query.min_value_key)
            .map(f64::to_bits)
            .hash(&mut h);
        palette.is_dark.hash(&mut h);
        palette.accent.h.to_bits().hash(&mut h);
        palette.accent.s.to_bits().hash(&mut h);
        palette.accent.l.to_bits().hash(&mut h);
        h.finish()
    }

    pub fn filter_series(
        &self,
        series: &[ChartSeries],
        filter_key: Option<&str>,
        toggle_key: Option<&str>,
        scale_key: Option<&str>,
        min_value_key: Option<&str>,
    ) -> Vec<ChartSeries> {
        use sage_core::widget_spec::ChartPoint;
        let filter = self.active_filter(filter_key);
        let include_opt = self.active_toggle(toggle_key);
        let scale = self.active_scale(scale_key);
        let min_v = self.active_min(min_value_key);
        let mut out = Vec::with_capacity(series.len());
        for s in series {
            if !include_opt && s.optional.unwrap_or(false) {
                continue;
            }
            if let (Some(f), Some(g)) = (filter, s.group.as_deref())
                && !g.eq_ignore_ascii_case(f)
            {
                continue;
            }
            let mut merged: Vec<ChartPoint> = Vec::new();
            let mut by_label: HashMap<(String, Option<String>), usize> = HashMap::new();
            let aggregate_groups = filter_key.is_some() && filter.is_none();
            for pt in &s.data {
                if !include_opt && pt.optional.unwrap_or(false) {
                    continue;
                }
                if let (Some(f), Some(g)) = (filter, pt.group.as_deref())
                    && !g.eq_ignore_ascii_case(f)
                {
                    continue;
                }
                let mut next = pt.clone();
                next.value *= scale;
                if let Some(v) = next.open.as_mut() {
                    *v *= scale;
                }
                if let Some(v) = next.high.as_mut() {
                    *v *= scale;
                }
                if let Some(v) = next.low.as_mut() {
                    *v *= scale;
                }
                if let Some(v) = next.close.as_mut() {
                    *v *= scale;
                }
                if min_v.is_some_and(|lo| next.value < lo && next.open.is_none()) {
                    continue;
                }
                if aggregate_groups && pt.group.is_some() && pt.open.is_none() {
                    let k = (next.label.clone(), next.target.clone());
                    if let Some(&idx) = by_label.get(&k) {
                        merged[idx].value += next.value;
                    } else {
                        by_label.insert(k, merged.len());
                        merged.push(next);
                    }
                } else {
                    merged.push(next);
                }
            }
            out.push(ChartSeries {
                data: merged,
                ..s.clone()
            });
        }
        out
    }
}
