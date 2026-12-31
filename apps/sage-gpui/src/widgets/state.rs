use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use gpui::{App, Entity, Subscription};
use gpui_component::input::InputState;
use sage_core::widget_spec::{
    ChartPoint, ChartSeries, FilterMode, KpiAggregate, KpiCompute, MAX_ACTION_PROMPT_CHARS,
    PartialWidgetPreview, TableFilterBinding, WidgetSpec, WidgetSpecError,
    parse_and_validate_widget, parse_partial_widget,
};

use crate::popover::PopoverAnchor;
use crate::state::WorkbenchState;

type CheckedSpec = Result<Arc<WidgetSpec>, WidgetSpecError>;

pub(super) struct CachedTableView {
    pub(super) state_hash: u64,
    pub(super) rows: Arc<Vec<Vec<String>>>,
    pub(super) shown: Arc<Vec<usize>>,
}

#[derive(Default)]
pub(crate) struct WidgetLocalState {
    parsed: Option<(String, CheckedSpec)>,
    streaming_parsed: Option<(String, Option<Arc<PartialWidgetPreview>>)>,
    pub(super) open_tabs: HashMap<String, usize>,
    pub(super) checked: HashMap<String, bool>,
    pub(super) sorted: HashMap<String, TableSort>,
    pub(super) strings: HashMap<String, String>,
    pub(super) numbers: HashMap<String, f64>,
    pub(super) bools: HashMap<String, bool>,
    pub(super) open_select: Option<(String, PopoverAnchor)>,
    pub(super) search_inputs: HashMap<String, (Entity<InputState>, Subscription)>,
    pub(super) table_cache: RefCell<HashMap<String, CachedTableView>>,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(super) struct TableSort {
    pub(super) column: usize,
    pub(super) ascending: bool,
}

impl WidgetLocalState {
    pub(super) fn spec_of(&mut self, json: &str) -> CheckedSpec {
        if let Some((_, spec)) = self.parsed.as_ref().filter(|(of, _)| of == json) {
            return spec.clone();
        }
        let spec = parse_and_validate_widget(json).map(Arc::new);
        *self = Self {
            parsed: Some((json.to_owned(), spec.clone())),
            ..Self::default()
        };
        spec
    }

    pub(super) fn streaming_spec_of(&mut self, json: &str) -> Option<Arc<PartialWidgetPreview>> {
        if let Some((_, cached)) = self.streaming_parsed.as_ref().filter(|(of, _)| of == json) {
            return cached.clone();
        }
        let preview = parse_partial_widget(json).map(Arc::new);
        self.streaming_parsed = Some((json.to_owned(), preview.clone()));
        preview
    }

    pub(super) fn sort_by(&mut self, table: String, column: usize) {
        let sort = self.sorted.get(&table);
        let ascending = sort.is_none_or(|sort| sort.column != column || !sort.ascending);
        self.sorted.insert(table, TableSort { column, ascending });
    }

    pub(super) fn select_val<'a>(
        &'a self,
        key: &str,
        default: Option<&'a str>,
        first: &'a str,
    ) -> &'a str {
        self.strings
            .get(key)
            .map(String::as_str)
            .or(default)
            .unwrap_or(first)
    }

    pub(super) fn slider_val(&self, key: &str, min: f64, max: f64, default: Option<f64>) -> f64 {
        self.numbers
            .get(key)
            .copied()
            .or(default)
            .unwrap_or(min)
            .clamp(min, max)
    }

    pub(super) fn toggle_val(&self, key: &str, default: bool) -> bool {
        self.bools.get(key).copied().unwrap_or(default)
    }

    pub(super) fn active_filter(&self, key: Option<&str>) -> Option<&str> {
        let val = self.strings.get(key?)?.trim();
        (!is_all_filter(val)).then_some(val)
    }

    pub(super) fn active_toggle(&self, key: Option<&str>) -> bool {
        key.and_then(|k| self.bools.get(k).copied()).unwrap_or(true)
    }

    pub(super) fn active_scale(&self, key: Option<&str>) -> f64 {
        key.and_then(|k| self.numbers.get(k).copied())
            .filter(|v| v.is_finite())
            .unwrap_or(1.0)
    }

    pub(super) fn active_min(&self, key: Option<&str>) -> Option<f64> {
        key.and_then(|k| self.numbers.get(k).copied())
            .filter(|v| v.is_finite())
    }

    pub(crate) fn eval_kpi(&self, compute: &KpiCompute) -> String {
        let filter = self.active_filter(compute.filter_key.as_deref());
        let include_opt = self.active_toggle(compute.toggle_key.as_deref());
        let scale = self.active_scale(compute.scale_key.as_deref());
        let min_v = self.active_min(compute.min_value_key.as_deref());
        let vals: Vec<f64> = compute
            .values
            .iter()
            .filter(|d| include_opt || !d.optional.unwrap_or(false))
            .filter(|d| match (filter, d.group.as_deref()) {
                (Some(f), Some(g)) => g.eq_ignore_ascii_case(f),
                (Some(_), None) => false,
                (None, _) => true,
            })
            .map(|d| d.value * scale)
            .filter(|&v| min_v.is_none_or(|lo| v >= lo))
            .collect();
        let agg = match compute.op {
            KpiAggregate::Sum => vals.iter().sum(),
            KpiAggregate::Avg => {
                if vals.is_empty() {
                    0.0
                } else {
                    vals.iter().sum::<f64>() / vals.len() as f64
                }
            }
            KpiAggregate::Count => vals.len() as f64,
            KpiAggregate::Min => vals.iter().copied().fold(f64::INFINITY, f64::min),
            KpiAggregate::Max => vals.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        };
        let agg = if agg.is_finite() { agg } else { 0.0 };
        let body = if compute.compact.unwrap_or(false) {
            format_compact_number(agg, compute.decimals)
        } else if let Some(dec) = compute.decimals {
            format!("{agg:.*}", usize::from(dec))
        } else {
            format_plain_number(agg)
        };
        format!(
            "{}{body}{}",
            compute.prefix.as_deref().unwrap_or(""),
            compute.suffix.as_deref().unwrap_or("")
        )
    }

    pub(crate) fn filter_series(
        &self,
        series: &[ChartSeries],
        filter_key: Option<&str>,
        toggle_key: Option<&str>,
        scale_key: Option<&str>,
        min_value_key: Option<&str>,
    ) -> Vec<ChartSeries> {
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

    pub(super) fn filter_table_rows(
        &self,
        columns: &[String],
        rows: &[Vec<String>],
        filter_by: &[TableFilterBinding],
        search_key: Option<&str>,
    ) -> Vec<usize> {
        let search = search_key
            .and_then(|k| self.strings.get(k))
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        let col_idx = |name: &str| columns.iter().position(|c| c.eq_ignore_ascii_case(name));
        (0..rows.len())
            .filter(|&row_i| {
                let row = &rows[row_i];
                if let Some(needle) = search.as_deref()
                    && !row.iter().any(|c| c.to_ascii_lowercase().contains(needle))
                {
                    return false;
                }
                for binding in filter_by {
                    let Some(ci) = col_idx(&binding.column) else {
                        continue;
                    };
                    let cell = row.get(ci).map_or("", String::as_str).trim();
                    match binding.mode {
                        FilterMode::Equals => {
                            if let Some(wanted) = self.active_filter(Some(&binding.bind_key))
                                && !cell.eq_ignore_ascii_case(wanted)
                            {
                                return false;
                            }
                        }
                        FilterMode::Contains => {
                            if let Some(needle) = self.strings.get(&binding.bind_key) {
                                let needle = needle.trim().to_ascii_lowercase();
                                if !needle.is_empty()
                                    && !cell.to_ascii_lowercase().contains(&needle)
                                {
                                    return false;
                                }
                            }
                        }
                        FilterMode::Min => {
                            if let Some(lo) = self.active_min(Some(&binding.bind_key))
                                && parse_cell_num(cell).is_some_and(|v| v < lo)
                            {
                                return false;
                            }
                        }
                        FilterMode::Max => {
                            if let Some(hi) = self.active_min(Some(&binding.bind_key))
                                && parse_cell_num(cell).is_some_and(|v| v > hi)
                            {
                                return false;
                            }
                        }
                        FilterMode::BoolTrue => {
                            if !self.active_toggle(Some(&binding.bind_key)) {
                                let low = cell.to_ascii_lowercase();
                                if matches!(low.as_str(), "true" | "1" | "yes" | "forecast") {
                                    return false;
                                }
                            }
                        }
                    }
                }
                true
            })
            .collect()
    }
}

pub(super) fn is_all_filter(val: &str) -> bool {
    let low = val.trim().to_ascii_lowercase();
    low.is_empty() || low == "all" || low.starts_with("all ")
}

pub fn parse_cell_num(cell: &str) -> Option<f64> {
    let raw = cell.trim();
    let (neg, rest) = if let Some(inner) = raw.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        (true, inner.trim())
    } else if let Some(after) = raw.strip_prefix('-') {
        (true, after.trim_start())
    } else {
        (false, raw.strip_prefix('+').map_or(raw, str::trim_start))
    };
    let s = rest.trim_start_matches(['$', '€', '£']);
    if neg && s.starts_with(['-', '+']) {
        return None;
    }
    let (neg, s) = match (neg, s.strip_prefix('-'), s.strip_prefix('+')) {
        (false, Some(after), _) => (true, after.trim_start()),
        (false, _, Some(after)) => (false, after.trim_start()),
        _ => (neg, s),
    };
    let (mult, body) = if let Some(b) = s.strip_suffix('M') {
        (1_000_000.0, b)
    } else if let Some(b) = s.strip_suffix(['K', 'k']) {
        (1_000.0, b)
    } else {
        (1.0, s.strip_suffix('%').unwrap_or(s))
    };
    let core = body.trim().replace(',', "");
    let n = core.parse::<f64>().ok()?;
    let val = if neg { -n.abs() } else { n } * mult;
    (!core.is_empty() && val.is_finite()).then_some(val)
}

pub(crate) fn format_compact_number(v: f64, decimals: Option<u8>) -> String {
    let abs = v.abs();
    let (scaled, unit) = if abs >= 1_000_000_000.0 {
        (v / 1_000_000_000.0, "B")
    } else if abs >= 1_000_000.0 {
        (v / 1_000_000.0, "M")
    } else if abs >= 1_000.0 {
        (v / 1_000.0, "K")
    } else {
        return match decimals {
            Some(d) => format!("{v:.*}", usize::from(d)),
            None => format_plain_number(v),
        };
    };
    let d = usize::from(
        decimals.unwrap_or(if (scaled - scaled.round()).abs() < 0.01 {
            0
        } else {
            2
        }),
    );
    let raw = format!("{scaled:.d$}");
    let trimmed = if raw.contains('.') {
        raw.trim_end_matches('0').trim_end_matches('.')
    } else {
        &raw
    };
    format!("{trimmed}{unit}")
}

pub(crate) fn format_plain_number(v: f64) -> String {
    if (v - v.round()).abs() < 0.001 && v.abs() < 1e12 {
        let n = v.round() as i64;
        format_with_commas(n)
    } else {
        let s = format!("{v:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

fn format_with_commas(n: i64) -> String {
    let neg = n < 0;
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if neg {
        out.push('-');
    }
    for (i, ch) in digits.chars().enumerate() {
        let left = digits.len() - i;
        if i > 0 && left.is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub(super) fn write_prompt_to_composer(state: &Entity<WorkbenchState>, prompt: &str, cx: &mut App) {
    let prompt = prompt.trim();
    if prompt.is_empty() || prompt.chars().count() > MAX_ACTION_PROMPT_CHARS {
        return;
    }
    state.update(cx, |state, cx| {
        let draft = state.composer_drafts.entry(state.active_chat_key());
        let draft = draft.or_default();
        let message = if draft.contains(prompt) {
            "Action prompt is already in the chat composer."
        } else {
            *draft = match draft.trim_end() {
                "" => prompt.to_owned(),
                written => format!("{written}\n\n{prompt}"),
            };
            "Staged action prompt in chat composer."
        };
        state.push_toast(message, false);
        cx.notify();
    });
}
