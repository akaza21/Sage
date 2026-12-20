//! Leaf state, bounded parse LRU cache, tone styling, table sorting, and guarded composer staging.

use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex};

use gpui::{App, Entity, Hsla};
use sage_core::widget_spec::{
    MAX_ACTION_PROMPT_CHARS, MAX_WIDGET_NODES, WidgetSpec, WidgetSpecError, WidgetTone,
    parse_and_validate_widget,
};

use crate::state::{DRAFT_CHAT_KEY, WorkbenchState};
use crate::theme::SagePalette;

const MAX_CHECKED_ENTRIES: usize = MAX_WIDGET_NODES * 16;
/// Bounded LRU capacity for parsed `WidgetSpec` entries across repaints.
pub const MAX_SPEC_CACHE_ENTRIES: usize = 8;

/// Dual-hash + byte-length fingerprint avoiding raw 128 KiB JSON copies on GPUI repaints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WidgetSpecFingerprint {
    pub len: usize,
    pub siphash: u64,
    pub fnv1a: u64,
}

impl WidgetSpecFingerprint {
    pub fn of(raw: &str) -> Self {
        let mut h = DefaultHasher::new();
        raw.hash(&mut h);
        let siphash = h.finish();
        let mut fnv: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in raw.as_bytes() {
            fnv ^= u64::from(b);
            fnv = fnv.wrapping_mul(0x0100_0000_01b3);
        }
        Self {
            len: raw.len(),
            siphash,
            fnv1a: fnv,
        }
    }
}

pub type CachedWidgetResult = Result<Arc<WidgetSpec>, WidgetSpecError>;

static WIDGET_SPEC_CACHE: Mutex<Option<VecDeque<(WidgetSpecFingerprint, CachedWidgetResult)>>> =
    Mutex::new(None);

/// Parses and validates widget JSON through a bounded 8-entry LRU cache so repeated GPUI
/// repaints skip copying, parsing, and re-validating unchanged payloads.
/// Returns `(fingerprint, parsed_result, cache_hit)`.
pub fn parse_widget_cached(raw: &str) -> (WidgetSpecFingerprint, CachedWidgetResult, bool) {
    let fp = WidgetSpecFingerprint::of(raw);
    {
        let mut guard = WIDGET_SPEC_CACHE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(cache) = guard.as_mut()
            && let Some(pos) = cache.iter().position(|(k, _)| *k == fp)
            && let Some((k, val)) = cache.remove(pos)
        {
            let cloned = val.clone();
            cache.push_back((k, val));
            return (fp, cloned, true);
        }
    }
    let parsed: CachedWidgetResult = parse_and_validate_widget(raw).map(Arc::new);
    let mut guard = WIDGET_SPEC_CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let cache = guard.get_or_insert_with(|| VecDeque::with_capacity(MAX_SPEC_CACHE_ENTRIES));
    if let Some(pos) = cache.iter().position(|(k, _)| *k == fp) {
        cache.remove(pos);
    } else if cache.len() >= MAX_SPEC_CACHE_ENTRIES {
        cache.pop_front();
    }
    cache.push_back((fp, parsed.clone()));
    (fp, parsed, false)
}

/// Clears the bounded widget spec parse cache (e.g. on idle or test isolation).
pub fn clear_widget_spec_cache() {
    let mut guard = WIDGET_SPEC_CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(cache) = guard.as_mut() {
        cache.clear();
    }
}

/// Bounded per-widget local interactive state (active tabs, checklist toggles, table sorts).
#[derive(Debug, Default)]
pub struct WidgetLocalState {
    pub(super) content_fp: Option<WidgetSpecFingerprint>,
    active_tabs: HashMap<String, usize>,
    checked_items: HashMap<String, bool>,
    table_sorts: HashMap<String, (usize, bool)>,
}

impl WidgetLocalState {
    /// Resets transient overrides when the artifact switches to a different JSON payload.
    pub fn sync_for_fp(&mut self, fp: WidgetSpecFingerprint) {
        if self.content_fp != Some(fp) {
            self.content_fp = Some(fp);
            self.active_tabs.clear();
            self.checked_items.clear();
            self.table_sorts.clear();
        }
    }

    pub fn active_tab(&self, path: &str, default_tab: usize, tab_count: usize) -> usize {
        if tab_count == 0 {
            return 0;
        }
        self.active_tabs
            .get(path)
            .copied()
            .unwrap_or(default_tab)
            .min(tab_count - 1)
    }

    pub fn set_active_tab(&mut self, path: String, index: usize) {
        if self.active_tabs.len() < MAX_WIDGET_NODES || self.active_tabs.contains_key(&path) {
            self.active_tabs.insert(path, index);
        }
    }

    pub fn is_checked(&self, key: &str, default_checked: bool) -> bool {
        self.checked_items
            .get(key)
            .copied()
            .unwrap_or(default_checked)
    }

    pub fn toggle_checked(&mut self, key: String, default_checked: bool) -> bool {
        let next = !self.is_checked(&key, default_checked);
        if self.checked_items.len() < MAX_CHECKED_ENTRIES || self.checked_items.contains_key(&key) {
            self.checked_items.insert(key, next);
        }
        next
    }

    pub fn table_sort(&self, path: &str) -> Option<(usize, bool)> {
        self.table_sorts.get(path).copied()
    }

    pub fn toggle_table_sort(&mut self, path: String, col: usize) -> (usize, bool) {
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
