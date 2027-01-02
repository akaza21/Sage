//! Pure numeric column auto-detection, summary statistics, chart aggregation, stats footer,
//! and lossless JSON export.

use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _,
    Subscription, px,
};
use gpui_component::h_flex;
use gpui_component::input::InputState;
use sage_core::widget_spec::{ChartKind, ChartPoint, ChartSeries};
use serde_json::{Map, Value};

use super::csv_parse::{CsvSort, CsvTable};
use crate::widgets::state::{format_compact_number, parse_cell_num};
use sage_gpui_core::theme::{MONO_FONT_FAMILY, SagePalette};
use sage_gpui_core::ui::words;

const MAX_SERIES: usize = 4;
pub const MAX_CSV_CHART_ROWS: usize = 200;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum CsvViewMode {
    #[default]
    Table,
    Chart,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(super) enum CsvChartKind {
    #[default]
    Bar,
    Line,
    Area,
    Pie,
}

impl CsvChartKind {
    pub(super) const ALL: [Self; 4] = [Self::Bar, Self::Line, Self::Area, Self::Pie];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Bar => "Bar",
            Self::Line => "Line",
            Self::Area => "Area",
            Self::Pie => "Pie",
        }
    }

    pub(super) const fn widget_kind(self) -> ChartKind {
        match self {
            Self::Bar => ChartKind::Bar,
            Self::Line => ChartKind::Line,
            Self::Area => ChartKind::Area,
            Self::Pie => ChartKind::Pie,
        }
    }
}

pub(super) struct CsvViewerState {
    pub(super) sort: Option<CsvSort>,
    pub(super) mode: CsvViewMode,
    pub(super) chart_kind: CsvChartKind,
    pub(super) x_col: Option<usize>,
    pub(super) y_cols: Vec<usize>,
    pub(super) filter: Entity<InputState>,
    pub(super) _typed: Subscription,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CsvNumericStats {
    pub col: usize,
    pub name: String,
    pub count: usize,
    pub skipped: usize,
    pub min: f64,
    pub max: f64,
    pub avg: f64,
    pub sum: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CsvChartData {
    pub series: Vec<ChartSeries>,
    pub labels: Vec<String>,
    pub total_rows: usize,
    pub sampled_rows: usize,
}

impl CsvChartData {
    pub fn truncation_note(&self) -> Option<String> {
        (self.total_rows > self.sampled_rows)
            .then(|| format!("First {} of {} rows", self.sampled_rows, self.total_rows))
    }
}

fn is_numeric_column(table: &CsvTable, rows: &[usize], col: usize) -> bool {
    let (mut non_empty, mut numeric) = (0usize, 0usize);
    for &r in rows.iter().take(200) {
        let cell = table.rows[r].get(col).map_or("", String::as_str).trim();
        if cell.is_empty() {
            continue;
        }
        non_empty += 1;
        if parse_cell_num(cell).is_some() {
            numeric += 1;
        }
    }
    non_empty > 0 && numeric * 2 >= non_empty
}

/// Auto-detects the default X label column and up to 4 numeric Y series columns.
pub fn detect_csv_chart_defaults(table: &CsvTable, rows: &[usize]) -> (usize, Vec<usize>) {
    let numeric: Vec<usize> = (0..table.headers.len())
        .filter(|&c| is_numeric_column(table, rows, c))
        .collect();
    let x_col = (0..table.headers.len())
        .find(|c| !numeric.contains(c))
        .unwrap_or(0);
    let y_cols: Vec<usize> = numeric
        .into_iter()
        .filter(|&c| c != x_col || table.headers.len() == 1)
        .take(MAX_SERIES)
        .collect();
    (x_col, y_cols)
}

/// Computes `count`/`min`/`max`/`avg`/`sum` over currently visible rows for each numeric column.
pub fn compute_numeric_stats(table: &CsvTable, rows: &[usize]) -> Vec<CsvNumericStats> {
    (0..table.headers.len())
        .filter(|&c| is_numeric_column(table, rows, c))
        .filter_map(|col| {
            let (mut count, mut skipped, mut min, mut max, mut sum) =
                (0usize, 0usize, f64::INFINITY, f64::NEG_INFINITY, 0.0_f64);
            for &r in rows {
                let raw = table.rows[r].get(col).map_or("", String::as_str).trim();
                if raw.is_empty() {
                    continue;
                }
                let Some(v) = parse_cell_num(raw) else {
                    skipped += 1;
                    continue;
                };
                count += 1;
                min = min.min(v);
                max = max.max(v);
                sum += v;
            }
            (count > 0).then(|| CsvNumericStats {
                col,
                name: table.headers[col].clone(),
                count,
                skipped,
                min,
                max,
                avg: sum / count as f64,
                sum,
            })
        })
        .collect()
}

/// Aggregates visible CSV rows into chart series: sums repeated labels in first-seen order,
/// omits empty/non-numeric cells, and caps sampling at [`MAX_CSV_CHART_ROWS`].
pub fn build_csv_chart_series(
    table: &CsvTable,
    rows: &[usize],
    x_col: usize,
    y_cols: &[usize],
) -> CsvChartData {
    let total_rows = rows.len();
    let sampled = &rows[..total_rows.min(MAX_CSV_CHART_ROWS)];
    let mut labels: Vec<String> = Vec::new();
    let mut by_label: HashMap<String, usize> = HashMap::new();
    let mut buckets: Vec<Vec<Option<f64>>> = Vec::new();
    for (i, &r) in sampled.iter().enumerate() {
        let mut parsed = Vec::with_capacity(y_cols.len());
        let mut any_numeric = false;
        for &col in y_cols {
            let v = table.rows[r]
                .get(col)
                .and_then(|s| parse_cell_num(s))
                .filter(|v| v.is_finite());
            any_numeric |= v.is_some();
            parsed.push(v);
        }
        let raw = table.rows[r].get(x_col).map_or("", String::as_str).trim();
        if !any_numeric && raw.is_empty() {
            continue;
        }
        let label = if raw.is_empty() {
            format!("Row {}", i + 1)
        } else {
            raw.to_owned()
        };
        let slot = match by_label.get(&label).copied() {
            Some(idx) => idx,
            None => {
                let idx = labels.len();
                labels.push(label.clone());
                by_label.insert(label, idx);
                buckets.push(vec![None; y_cols.len()]);
                idx
            }
        };
        for (si, val) in parsed.into_iter().enumerate() {
            if let Some(v) = val {
                buckets[slot][si] = Some(buckets[slot][si].unwrap_or(0.0) + v);
            }
        }
    }
    let series = y_cols
        .iter()
        .enumerate()
        .map(|(si, &col)| {
            let data = labels
                .iter()
                .enumerate()
                .filter_map(|(li, label)| {
                    let value = buckets[li][si]?;
                    Some(ChartPoint {
                        label: label.clone(),
                        value,
                        open: None,
                        high: None,
                        low: None,
                        close: None,
                        target: None,
                        group: None,
                        optional: None,
                        tone: None,
                    })
                })
                .collect();
            ChartSeries {
                name: table.headers[col].clone(),
                data,
                tone: None,
                group: None,
                optional: None,
            }
        })
        .collect();
    CsvChartData {
        series,
        labels,
        total_rows,
        sampled_rows: sampled.len(),
    }
}

fn json_cell_value(cell: &str) -> Value {
    let trimmed = cell.trim();
    if trimmed == cell && !trimmed.is_empty() {
        if let Ok(n) = trimmed.parse::<i64>()
            && n.to_string() == trimmed
        {
            return Value::Number(n.into());
        }
        if let Ok(n) = trimmed.parse::<u64>()
            && n.to_string() == trimmed
        {
            return Value::Number(n.into());
        }
        if let Ok(n) = trimmed.parse::<f64>()
            && n.is_finite()
            && let Some(num) = serde_json::Number::from_f64(n)
            && num.to_string() == trimmed
        {
            return Value::Number(num);
        }
    }
    Value::String(cell.to_owned())
}

fn unique_json_headers(headers: &[String]) -> Vec<String> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut used: HashSet<String> = HashSet::with_capacity(headers.len());
    headers
        .iter()
        .map(|h| {
            let count = counts.entry(h.as_str()).or_insert(0);
            *count += 1;
            let mut key = if *count == 1 {
                h.clone()
            } else {
                format!("{h}_{count}")
            };
            while !used.insert(key.clone()) {
                *count += 1;
                key = format!("{h}_{count}");
            }
            key
        })
        .collect()
}

/// Serializes the visible CSV rows as a pretty JSON array of `{header: value}` objects.
pub fn serialize_csv_as_json(table: &CsvTable, rows: &[usize]) -> Vec<u8> {
    let headers = unique_json_headers(&table.headers);
    let items: Vec<Value> = rows
        .iter()
        .map(|&r| {
            let mut obj = Map::with_capacity(headers.len());
            for (ci, header) in headers.iter().enumerate() {
                let cell = table.rows[r].get(ci).map_or("", String::as_str);
                obj.insert(header.clone(), json_cell_value(cell));
            }
            Value::Object(obj)
        })
        .collect();
    serde_json::to_vec_pretty(&items).unwrap_or_else(|_| b"[]".to_vec())
}

pub(super) fn render_stats_footer(stats: &[CsvNumericStats], p: SagePalette) -> Option<AnyElement> {
    if stats.is_empty() {
        return None;
    }
    let chips = stats.iter().take(6).map(|st| {
        let mut text = format!(
            "{}: min {} · max {} · avg {} · sum {}",
            st.name,
            format_compact_number(st.min, Some(1)),
            format_compact_number(st.max, Some(1)),
            format_compact_number(st.avg, Some(1)),
            format_compact_number(st.sum, Some(1)),
        );
        if st.skipped > 0 {
            text.push_str(&format!(" ({} skipped)", st.skipped));
        }
        words(10.5, p.text_muted, text)
            .px(px(6.0))
            .py(px(2.0))
            .rounded(px(4.0))
            .bg(p.subcard)
            .font_family(MONO_FONT_FAMILY)
            .flex_shrink_0()
    });
    Some(
        h_flex()
            .debug_selector(|| "csv-stats-footer".into())
            .w_full()
            .flex_wrap()
            .gap(px(6.0))
            .px(px(10.0))
            .py(px(6.0))
            .border_t_1()
            .border_color(p.hairline)
            .children(chips)
            .into_any_element(),
    )
}
