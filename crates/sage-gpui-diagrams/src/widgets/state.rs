use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use gpui::{App, Entity, Subscription};
use gpui_component::input::InputState;
use sage_core::widget_spec::{
    ChartKind, ChartSeries, FilterMode, KpiAggregate, KpiCompute, MAX_ACTION_PROMPT_CHARS,
    PartialWidgetPreview, SharedTableData, TableFilterBinding, WidgetSpec, WidgetSpecError,
    parse_and_validate_widget, parse_partial_widget,
};

use super::chart_cache::CachedChartSnapshot;
pub use super::format::parse_cell_num;
pub(crate) use super::format::{format_compact_number, format_plain_number};
use sage_gpui_core::popover::PopoverAnchor;
use sage_gpui_core::state::WorkbenchState;

type CheckedSpec = Result<Arc<WidgetSpec>, WidgetSpecError>;

pub(super) struct CachedTableView {
    pub(super) state_hash: u64,
    pub(super) data: Arc<SharedTableData>,
    pub(super) shown: Arc<[usize]>,
}

pub struct ChartQuery<'a> {
    pub path: &'a str,
    pub kind: ChartKind,
    pub series: &'a [ChartSeries],
    pub filter_key: Option<&'a str>,
    pub toggle_key: Option<&'a str>,
    pub scale_key: Option<&'a str>,
    pub min_value_key: Option<&'a str>,
}

#[derive(Default)]
pub struct WidgetLocalState {
    parsed: Option<(String, CheckedSpec)>,
    streaming_parsed: Option<(String, Option<Arc<PartialWidgetPreview>>)>,
    pub(super) spec_rev: u64,
    pub(super) open_tabs: HashMap<String, usize>,
    pub(super) checked: HashMap<String, bool>,
    pub(super) sorted: HashMap<String, TableSort>,
    pub(super) strings: HashMap<String, String>,
    pub(super) numbers: HashMap<String, f64>,
    pub(super) bools: HashMap<String, bool>,
    pub(super) open_select: Option<(String, PopoverAnchor)>,
    pub(super) search_inputs: HashMap<String, (Entity<InputState>, Subscription)>,
    pub(super) table_cache: RefCell<HashMap<String, CachedTableView>>,
    pub(super) chart_cache: RefCell<HashMap<String, Arc<CachedChartSnapshot>>>,
    pub(super) chart_builds: Cell<u64>,
    pub(super) table_builds: Cell<u64>,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub struct TableSort {
    pub column: usize,
    pub ascending: bool,
}

impl WidgetLocalState {
    pub fn spec_rev(&self) -> u64 {
        self.spec_rev
    }

    pub fn chart_build_count(&self) -> u64 {
        self.chart_builds.get()
    }

    pub fn table_build_count(&self) -> u64 {
        self.table_builds.get()
    }

    pub fn spec_of(&mut self, json: &str) -> CheckedSpec {
        if let Some((_, spec)) = self.parsed.as_ref().filter(|(of, _)| of == json) {
            return spec.clone();
        }
        let next_rev = self.spec_rev.wrapping_add(1);
        let chart_builds = self.chart_builds.get();
        let table_builds = self.table_builds.get();
        let spec = parse_and_validate_widget(json).map(Arc::new);
        *self = Self {
            parsed: Some((json.to_owned(), spec.clone())),
            spec_rev: next_rev,
            chart_builds: Cell::new(chart_builds),
            table_builds: Cell::new(table_builds),
            ..Self::default()
        };
        spec
    }

    pub(super) fn streaming_spec_of(&mut self, json: &str) -> Option<Arc<PartialWidgetPreview>> {
        if let Some((_, cached)) = self.streaming_parsed.as_ref().filter(|(of, _)| of == json) {
            return cached.clone();
        }
        self.spec_rev = self.spec_rev.wrapping_add(1);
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

    pub fn eval_kpi(&self, compute: &KpiCompute) -> String {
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
