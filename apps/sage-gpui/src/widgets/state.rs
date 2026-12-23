//! Leaf per-artifact state, private keyed parse cache, tone styling, table sorting, and guarded
//! composer staging for native GPUI widgets.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use gpui::{App, Entity, Hsla};
use sage_core::widget_spec::{
    MAX_ACTION_PROMPT_CHARS, MAX_WIDGET_NODES, WidgetSpec, WidgetSpecError, WidgetTone,
    parse_and_validate_widget,
};

use crate::state::{DRAFT_CHAT_KEY, WorkbenchState};
use crate::theme::SagePalette;

const MAX_CHECKED_ENTRIES: usize = MAX_WIDGET_NODES * 16;

type CachedSpec = Result<Arc<WidgetSpec>, WidgetSpecError>;

fn content_key(raw: &str) -> (u64, usize) {
    let mut h = DefaultHasher::new();
    raw.hash(&mut h);
    (h.finish(), raw.len())
}

/// Bounded per-artifact interactive state + private parsed-spec cache dropped automatically
/// when the GPUI view closes.
#[derive(Debug, Default)]
pub(super) struct WidgetLocalState {
    cached: Option<(u64, usize, CachedSpec)>,
    active_tabs: HashMap<String, usize>,
    checked_items: HashMap<String, bool>,
    table_sorts: HashMap<String, (usize, bool)>,
}

impl WidgetLocalState {
    /// Returns the cached `Arc<WidgetSpec>` (or error) when `(hash, len)` matches, otherwise
    /// parses and validates once, caches the result, and resets transient interactive state.
    pub(super) fn resolve_spec(&mut self, raw: &str) -> CachedSpec {
        let (hash, len) = content_key(raw);
        if let Some((cached_hash, cached_len, res)) = &self.cached
            && *cached_hash == hash
            && *cached_len == len
        {
            return res.clone();
        }
        let parsed: CachedSpec = parse_and_validate_widget(raw).map(Arc::new);
        self.cached = Some((hash, len, parsed.clone()));
        self.active_tabs.clear();
        self.checked_items.clear();
        self.table_sorts.clear();
        parsed
    }

    pub(super) fn active_tab(&self, path: &str, default_tab: usize, tab_count: usize) -> usize {
        if tab_count == 0 {
            return 0;
        }
        self.active_tabs
            .get(path)
            .copied()
            .unwrap_or(default_tab)
            .min(tab_count - 1)
    }

    pub(super) fn set_active_tab(&mut self, path: String, index: usize) {
        if self.active_tabs.len() < MAX_WIDGET_NODES || self.active_tabs.contains_key(&path) {
            self.active_tabs.insert(path, index);
        }
    }

    pub(super) fn is_checked(&self, key: &str, default_checked: bool) -> bool {
        self.checked_items
            .get(key)
            .copied()
            .unwrap_or(default_checked)
    }

    pub(super) fn toggle_checked(&mut self, key: String, default_checked: bool) -> bool {
        let next = !self.is_checked(&key, default_checked);
        if self.checked_items.len() < MAX_CHECKED_ENTRIES || self.checked_items.contains_key(&key) {
            self.checked_items.insert(key, next);
        }
        next
    }

    pub(super) fn table_sort(&self, path: &str) -> Option<(usize, bool)> {
        self.table_sorts.get(path).copied()
    }

    pub(super) fn toggle_table_sort(&mut self, path: String, col: usize) -> (usize, bool) {
        let next = match self.table_sorts.get(&path).copied() {
            Some((prev_col, asc)) if prev_col == col => (col, !asc),
            _ => (col, true),
        };
        if self.table_sorts.len() < MAX_WIDGET_NODES || self.table_sorts.contains_key(&path) {
            self.table_sorts.insert(path, next);
        }
        next
    }
}

/// Stages an `action_button`'s prompt into the active chat's Composer draft without
/// auto-sending or executing any tool. Returns `true` when the composer draft changed.
pub fn stage_widget_action_prompt(
    state: &Entity<WorkbenchState>,
    prompt: &str,
    cx: &mut App,
) -> bool {
    let trimmed = prompt.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_ACTION_PROMPT_CHARS {
        return false;
    }
    state.update(cx, |s, cx| {
        let key = s
            .active_chat_id
            .clone()
            .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
        let existing = s
            .composer_drafts
            .get(&key)
            .map(String::as_str)
            .unwrap_or("");
        if existing.contains(trimmed) {
            s.push_toast("Action prompt is already in the chat composer.", false);
            cx.notify();
            return false;
        }
        let next = if !existing.trim().is_empty() {
            format!("{}\n\n{trimmed}", existing.trim_end())
        } else {
            trimmed.to_owned()
        };
        s.composer_drafts.insert(key, next);
        s.save_unsent_text_soon(cx);
        s.push_toast("Staged action prompt in chat composer.", false);
        cx.notify();
        true
    })
}

/// Pure table row sorter used by native widget tables (numeric-aware, case-insensitive fallback).
pub fn sort_table_row_indices(rows: &[Vec<String>], sort: Option<(usize, bool)>) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..rows.len()).collect();
    let Some((col, ascending)) = sort else {
        return indices;
    };
    indices.sort_by(|&a, &b| {
        let av = rows[a].get(col).map(String::as_str).unwrap_or("");
        let bv = rows[b].get(col).map(String::as_str).unwrap_or("");
        let ord = match (parse_sortable_number(av), parse_sortable_number(bv)) {
            (Some(na), Some(nb)) => na.total_cmp(&nb),
            _ => av.to_ascii_lowercase().cmp(&bv.to_ascii_lowercase()),
        };
        if ascending { ord } else { ord.reverse() }
    });
    indices
}

fn parse_sortable_number(raw: &str) -> Option<f64> {
    let cleaned = raw
        .trim()
        .trim_start_matches(['$', '€', '£', '+'])
        .trim_end_matches('%')
        .replace(',', "");
    if cleaned.is_empty() {
        return None;
    }
    cleaned.parse::<f64>().ok().filter(|v| v.is_finite())
}

pub(super) fn tone_color(tone: WidgetTone, p: &SagePalette) -> Hsla {
    match tone {
        WidgetTone::Neutral => p.text_secondary,
        WidgetTone::Positive => p.success,
        WidgetTone::Negative => p.danger,
        WidgetTone::Warning => p.warning,
        WidgetTone::Accent => p.accent,
    }
}

pub(super) fn tone_surface(tone: WidgetTone, p: &SagePalette) -> Hsla {
    match tone {
        WidgetTone::Neutral => p.fill_soft,
        WidgetTone::Positive => p.success.opacity(if p.is_dark { 0.16 } else { 0.12 }),
        WidgetTone::Negative => p.danger_surface,
        WidgetTone::Warning => p.warning.opacity(if p.is_dark { 0.16 } else { 0.12 }),
        WidgetTone::Accent => p.accent_surface,
    }
}
