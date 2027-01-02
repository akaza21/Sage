//! Shared, cheap-clone (`Arc`-backed) plot and table data seams for Tier 1 GPUI widgets (`#1392`).

use std::collections::HashMap;
use std::ops::Deref;
use std::sync::Arc;

use super::fingerprint::{chart_series_fingerprint, table_content_fingerprint};
use super::types::ChartSeries;

/// Cheap-clone `Arc` wrapper around a single `ChartSeries` with precomputed fingerprint (`#1392`).
#[derive(Debug, Clone, PartialEq)]
pub struct SharedChartSeries {
    inner: Arc<ChartSeries>,
    fingerprint: u64,
}

impl SharedChartSeries {
    pub fn new(series: ChartSeries) -> Self {
        let fingerprint = series.content_fingerprint();
        Self {
            inner: Arc::new(series),
            fingerprint,
        }
    }

    pub fn from_arc(inner: Arc<ChartSeries>) -> Self {
        let fingerprint = inner.content_fingerprint();
        Self { inner, fingerprint }
    }

    pub fn as_series(&self) -> &ChartSeries {
        &self.inner
    }

    pub const fn fingerprint(&self) -> u64 {
        self.fingerprint
    }

    pub fn strong_count(&self) -> usize {
        Arc::strong_count(&self.inner)
    }
}

impl Deref for SharedChartSeries {
    type Target = ChartSeries;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

/// Aligned row of plot labels and per-series optional values (preserving sparse `None` gaps).
#[derive(Debug, Clone, PartialEq)]
pub struct AlignedPlotRow {
    pub label: String,
    pub values: Vec<Option<f64>>,
}

/// Immutable `Arc`-backed plot snapshot shared across paint, hover, and lazy PNG/SVG export (`#1392`).
///
/// Cloning `SharedPlotData` increments only `Arc` refcounts and never deep-clones `ChartSeries`
/// or `ChartPoint` data.
#[derive(Debug, Clone, PartialEq)]
pub struct SharedPlotData {
    pub revision: u64,
    pub fingerprint: u64,
    pub series: Arc<[ChartSeries]>,
    pub aligned_rows: Arc<[AlignedPlotRow]>,
}

impl SharedPlotData {
    pub fn from_series(revision: u64, series: Vec<ChartSeries>) -> Self {
        Self::from_series_ordered(revision, series, &[])
    }

    pub fn from_series_ordered(
        revision: u64,
        series: Vec<ChartSeries>,
        ordered_labels: &[String],
    ) -> Self {
        let fingerprint = chart_series_fingerprint(&series);
        let aligned = align_series_rows(&series, ordered_labels);
        Self {
            revision,
            fingerprint,
            series: Arc::from(series),
            aligned_rows: Arc::from(aligned),
        }
    }

    pub const fn matches_revision(&self, revision: u64, fingerprint: u64) -> bool {
        self.revision == revision && self.fingerprint == fingerprint
    }

    pub fn is_empty(&self) -> bool {
        self.series.iter().all(|s| s.data.is_empty())
    }

    pub fn series_count(&self) -> usize {
        self.series.len()
    }

    pub fn point_count(&self) -> usize {
        self.series.iter().map(|s| s.data.len()).sum()
    }

    pub fn value_bounds(&self) -> Option<(f64, f64)> {
        let mut min_val = f64::INFINITY;
        let mut max_val = f64::NEG_INFINITY;
        for row in self.aligned_rows.iter() {
            for value in row.values.iter().flatten().copied() {
                if value.is_finite() {
                    min_val = min_val.min(value);
                    max_val = max_val.max(value);
                }
            }
        }
        (min_val.is_finite() && max_val.is_finite()).then_some((min_val, max_val))
    }

    pub fn series_strong_count(&self) -> usize {
        Arc::strong_count(&self.series)
    }
}

/// Immutable `Arc`-backed table snapshot keyed by exact revision and cell content fingerprint (`#1392`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedTableData {
    pub revision: u64,
    pub fingerprint: u64,
    pub columns: Arc<[String]>,
    pub rows: Arc<[Vec<String>]>,
}

impl SharedTableData {
    pub fn from_parts(revision: u64, columns: Vec<String>, rows: Vec<Vec<String>>) -> Self {
        let fingerprint = table_content_fingerprint(&columns, &rows);
        Self {
            revision,
            fingerprint,
            columns: Arc::from(columns),
            rows: Arc::from(rows),
        }
    }

    pub const fn matches(&self, revision: u64, fingerprint: u64) -> bool {
        self.revision == revision && self.fingerprint == fingerprint
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub fn col_count(&self) -> usize {
        self.columns.len()
    }
}

fn align_series_rows(series: &[ChartSeries], ordered_labels: &[String]) -> Vec<AlignedPlotRow> {
    let count = series.len();
    let mut rows: Vec<AlignedPlotRow> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    for lbl in ordered_labels {
        if !places.contains_key(lbl) {
            places.insert(lbl.clone(), rows.len());
            rows.push(AlignedPlotRow {
                label: lbl.clone(),
                values: vec![None; count],
            });
        }
    }
    let shift_insert = |rows: &mut Vec<AlignedPlotRow>,
                        places: &mut HashMap<String, usize>,
                        at: usize,
                        items: &[(&str, f64)],
                        col: usize| {
        let delta = items.len();
        for pos in places.values_mut() {
            if *pos >= at {
                *pos += delta;
            }
        }
        for (offset, &(lbl, val)) in items.iter().enumerate() {
            let mut values = vec![None; count];
            values[col] = Some(val);
            rows.insert(
                at + offset,
                AlignedPlotRow {
                    label: lbl.to_owned(),
                    values,
                },
            );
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
                let cell = &mut rows[pos].values[col];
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
