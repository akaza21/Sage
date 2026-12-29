//! Pure numeric column auto-detection, summary statistics, stats footer, and JSON export.

use gpui::{
    AnyElement, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _,
    Subscription, px,
};
use gpui_component::h_flex;
use gpui_component::input::InputState;
use sage_core::widget_spec::ChartKind;
use serde_json::{Map, Value};

use super::csv_parse::{CsvSort, CsvTable};
use crate::theme::{MONO_FONT_FAMILY, SagePalette};
use crate::ui::words;
use crate::widgets::state::{format_compact_number, parse_cell_num};

const MAX_SERIES: usize = 4;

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
    pub min: f64,
    pub max: f64,
    pub avg: f64,
    pub sum: f64,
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
            let (mut count, mut min, mut max, mut sum) =
                (0usize, f64::INFINITY, f64::NEG_INFINITY, 0.0_f64);
            for &r in rows {
                let Some(v) = table.rows[r].get(col).and_then(|s| parse_cell_num(s)) else {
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
                min,
                max,
                avg: sum / count as f64,
                sum,
            })
        })
        .collect()
}

/// Serializes the visible CSV rows as a pretty JSON array of `{header: value}` objects.
pub fn serialize_csv_as_json(table: &CsvTable, rows: &[usize]) -> Vec<u8> {
    let items: Vec<Value> = rows
        .iter()
        .map(|&r| {
            let mut obj = Map::with_capacity(table.headers.len());
            for (ci, header) in table.headers.iter().enumerate() {
                let cell = table.rows[r].get(ci).map_or("", String::as_str);
                let val = parse_cell_num(cell)
                    .filter(|_| {
                        !cell.trim().starts_with(['$', '€', '£']) && !cell.trim().ends_with('%')
                    })
                    .and_then(serde_json::Number::from_f64)
                    .map_or_else(|| Value::String(cell.to_owned()), Value::Number);
                obj.insert(header.clone(), val);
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
        let text = format!(
            "{}: min {} · max {} · avg {} · sum {}",
            st.name,
            format_compact_number(st.min, Some(1)),
            format_compact_number(st.max, Some(1)),
            format_compact_number(st.avg, Some(1)),
            format_compact_number(st.sum, Some(1)),
        );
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
