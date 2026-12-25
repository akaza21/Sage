//! Live renderer-backed Find-in-chat registry (`S-62`, `S-102`) and UTF-8 case-insensitive finder.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use gpui::{App, Entity, EntityId, Global, WeakEntity};
use gpui_component::text::TextViewState;

use super::selection_scope::SelectionScope;

const PRUNE_EVERY_REGISTRATIONS: usize = 64;

/// Finds all non-overlapping case-insensitive UTF-8 byte ranges of `needle_lower` in `haystack`.
///
/// Maps each lowercased match back to valid byte boundaries in the original `haystack` so
/// Unicode characters whose lowercase expands in UTF-8 length never slice mid-char.
pub fn find_case_insensitive_ranges(haystack: &str, needle_lower: &str) -> Vec<Range<usize>> {
    if needle_lower.is_empty() || haystack.is_empty() {
        return Vec::new();
    }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let lower = haystack.to_ascii_lowercase();
        let mut out = Vec::new();
        let mut pos = 0usize;
        while let Some(rel) = lower[pos..].find(needle_lower) {
            let start = pos + rel;
            let end = start + needle_lower.len();
            out.push(start..end);
            pos = end;
        }
        return out;
    }
    let mut lowered = String::with_capacity(haystack.len());
    let mut byte_map: Vec<usize> = Vec::with_capacity(haystack.len() + 1);
    for (orig_idx, ch) in haystack.char_indices() {
        for lc in ch.to_lowercase() {
            let start_len = lowered.len();
            lowered.push(lc);
            for _ in start_len..lowered.len() {
                byte_map.push(orig_idx);
            }
        }
    }
    byte_map.push(haystack.len());

    let mut out = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = lowered[pos..].find(needle_lower) {
        let l_start = pos + rel;
        let l_end = l_start + needle_lower.len();
        let o_start = byte_map[l_start];
        let o_end = byte_map[l_end];
        if o_start < o_end && haystack.is_char_boundary(o_start) && haystack.is_char_boundary(o_end)
        {
            out.push(o_start..o_end);
        }
        pos = l_end;
    }
    out
}

type SegmentViewList = Vec<(usize, WeakEntity<TextViewState>)>;
type FindInvalidator = Rc<dyn Fn(&mut App)>;

/// Live registry mapping `(SelectionScope, item_id)` -> mounted `(seg_idx, WeakEntity<TextViewState>)`
/// so Find-in-chat counts matches on the exact `RenderedText` produced by `TextViewState` (`S-62`).
#[derive(Default)]
pub struct RenderedFindRegistry {
    views: HashMap<(SelectionScope, String), SegmentViewList>,
    invalidators: HashMap<SelectionScope, FindInvalidator>,
    registrations_since_prune: usize,
    resting: HashMap<SelectionScope, HashSet<EntityId>>,
}

impl Global for RenderedFindRegistry {}

impl RenderedFindRegistry {
    fn ensure(cx: &mut App) -> &mut Self {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        cx.global_mut::<Self>()
    }

    pub fn set_invalidator(scope: SelectionScope, callback: Rc<dyn Fn(&mut App)>, cx: &mut App) {
        Self::ensure(cx).invalidators.insert(scope, callback);
    }

    fn prune_scope_in_place(reg: &mut Self, scope: SelectionScope) {
        reg.views.retain(|(sc, _), list| {
            list.retain(|(_, w)| *sc != scope || w.upgrade().is_some());
            !list.is_empty()
        });
        reg.registrations_since_prune = 0;
    }

    pub fn register_view(
        scope: SelectionScope,
        item_id: &str,
        seg_idx: usize,
        view: WeakEntity<TextViewState>,
        notify_if_changed: bool,
        cx: &mut App,
    ) {
        let target_id = view.entity_id();
        let cb = {
            let reg = Self::ensure(cx);
            reg.registrations_since_prune = reg.registrations_since_prune.saturating_add(1);
            if reg.registrations_since_prune >= PRUNE_EVERY_REGISTRATIONS {
                Self::prune_scope_in_place(reg, scope);
            }
            let entry = reg.views.entry((scope, item_id.to_owned())).or_default();
            entry.retain(|(_, w)| w.upgrade().is_some());
            let mut changed = false;
            if let Some(slot) = entry.iter_mut().find(|(idx, _)| *idx == seg_idx) {
                if slot.1.entity_id() != target_id {
                    slot.1 = view;
                    changed = true;
                }
            } else {
                entry.push((seg_idx, view));
                entry.sort_by_key(|(idx, _)| *idx);
                changed = true;
            }
            (changed && notify_if_changed)
                .then(|| reg.invalidators.get(&scope).cloned())
                .flatten()
        };
        if let Some(cb) = cb {
            cb(cx);
        }
    }

    pub(super) fn set_resting_views(scope: SelectionScope, views: HashSet<EntityId>, cx: &mut App) {
        Self::ensure(cx).resting.insert(scope, views);
    }

    pub(super) fn notify_scope_dirty(scope: SelectionScope, cx: &mut App) {
        let cb = cx
            .try_global::<Self>()
            .and_then(|reg| reg.invalidators.get(&scope).cloned());
        if let Some(cb) = cb {
            cb(cx);
        }
    }

    pub fn clear_scope(scope: SelectionScope, cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.global_mut::<Self>()
                .views
                .retain(|(sc, _), _| *sc != scope);
        }
    }

    /// Returns all currently mounted `(seg_idx, Entity<TextViewState>)` for `(scope, item_id)`
    /// ordered by `seg_idx`.
    pub fn views_for_item(
        scope: SelectionScope,
        item_id: &str,
        cx: &App,
    ) -> Vec<(usize, Entity<TextViewState>)> {
        cx.try_global::<Self>()
            .and_then(|reg| reg.views.get(&(scope, item_id.to_owned())))
            .into_iter()
            .flatten()
            .filter_map(|(idx, view)| Some((*idx, view.upgrade()?)))
            .collect()
    }

    pub(super) fn view_of(
        scope: SelectionScope,
        item_id: &str,
        segment: usize,
        cx: &App,
    ) -> Option<Entity<TextViewState>> {
        let views = Self::views_for_item(scope, item_id, cx);
        views
            .into_iter()
            .find_map(|(ix, view)| (ix == segment).then_some(view))
    }

    /// Returns all currently drawn `(item_id, seg_idx, Entity<TextViewState>)` in `scope`.
    pub fn all_views_in_scope(
        scope: SelectionScope,
        cx: &App,
    ) -> Vec<(String, usize, Entity<TextViewState>)> {
        let Some(reg) = cx.try_global::<Self>() else {
            return Vec::new();
        };
        let resting = reg.resting.get(&scope);
        reg.views
            .iter()
            .filter(|((view_scope, _), _)| *view_scope == scope)
            .flat_map(|((_, item_id), views)| views.iter().map(move |view| (item_id, view)))
            .filter(|(_, (_, view))| !resting.is_some_and(|ids| ids.contains(&view.entity_id())))
            .filter_map(|(item_id, (idx, view))| Some((item_id.clone(), *idx, view.upgrade()?)))
            .collect()
    }
}

/// Counts case-insensitive Find matches directly from `gpui-base`'s `TextViewState` rendered text.
pub fn count_text_view_find_matches(
    tv_state: &Entity<TextViewState>,
    needle_lower: &str,
    cx: &App,
) -> usize {
    if needle_lower.is_empty() {
        return 0;
    }
    let rendered = tv_state.read(cx).rendered_text();
    find_case_insensitive_ranges(rendered.as_str(), needle_lower).len()
}
