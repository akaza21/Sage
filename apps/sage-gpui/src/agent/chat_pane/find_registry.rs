//! Live renderer-backed Find-in-chat registry (`S-62`) and UTF-8 case-insensitive range finder.

use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::ops::Range;
use std::rc::Rc;

use gpui::{App, AppContext as _, Entity, Global, Subscription, WeakEntity};
use gpui_component::text::{RenderedText, TextViewState};

use super::md_preprocess::preprocess_chat_markdown;
use super::selectable_md::SelectionScope;
use crate::mermaid::{MarkdownSegment, has_mermaid_blocks, split_mermaid_blocks};

/// Maximum number of unmounted Markdown segments cached for Find-in-chat (`S-86`).
pub const MAX_FIND_PARSE_CACHE: usize = 64;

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

    pub fn register_view(
        scope: SelectionScope,
        item_id: &str,
        seg_idx: usize,
        view: WeakEntity<TextViewState>,
        notify_if_changed: bool,
        cx: &mut App,
    ) {
        let target_id = view.entity_id();
        let (changed, cb) = {
            let reg = Self::ensure(cx);
            reg.views.retain(|(sc, _), list| {
                if *sc == scope {
                    list.retain(|(_, w)| w.upgrade().is_some());
                    !list.is_empty()
                } else {
                    true
                }
            });
            let entry = reg.views.entry((scope, item_id.to_owned())).or_default();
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
            let cb = (changed && notify_if_changed)
                .then(|| reg.invalidators.get(&scope).cloned())
                .flatten();
            (changed, cb)
        };
        if changed && let Some(cb) = cb {
            cb(cx);
        }
    }

    pub fn scope_entry_count(scope: SelectionScope, cx: &App) -> usize {
        cx.try_global::<Self>().map_or(0, |reg| {
            reg.views.keys().filter(|(sc, _)| *sc == scope).count()
        })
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
        let Some(reg) = cx.try_global::<Self>() else {
            return Vec::new();
        };
        let Some(list) = reg.views.get(&(scope, item_id.to_owned())) else {
            return Vec::new();
        };
        list.iter()
            .filter_map(|(idx, w)| w.upgrade().map(|e| (*idx, e)))
            .collect()
    }
}

struct CachedFindSegment {
    source_hash: u64,
    state: Entity<TextViewState>,
    _sub: Subscription,
}

/// Bounded per-pane cache of `TextViewState::markdown` parses for loaded but currently unmounted
/// (collapsed or off-screen) transcript items (`S-86`). Uses the exact same `gpui-base` parser
/// as rendered turns with zero duplicate Markdown interpreter.
#[derive(Default)]
pub struct UnmountedFindParseCache {
    entries: HashMap<(String, usize), CachedFindSegment>,
    order: VecDeque<(String, usize)>,
}

impl UnmountedFindParseCache {
    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn get_or_parse(
        &mut self,
        item_id: &str,
        seg_idx: usize,
        raw_markdown: &str,
        scope: SelectionScope,
        cx: &mut App,
    ) -> Entity<TextViewState> {
        let mut hasher = DefaultHasher::new();
        raw_markdown.hash(&mut hasher);
        let source_hash = hasher.finish();
        let key = (item_id.to_owned(), seg_idx);
        if let Some(existing) = self.entries.get(&key)
            && existing.source_hash == source_hash
        {
            return existing.state.clone();
        }
        let processed = preprocess_chat_markdown(raw_markdown);
        let state = cx.new(|cx| TextViewState::markdown(processed.as_str(), cx));
        let mut last_rendered: RenderedText = state.read(cx).rendered_text();
        let sub = cx.observe(&state, move |tv, cx| {
            let cur = tv.read(cx).rendered_text();
            if cur != last_rendered {
                last_rendered = cur;
                RenderedFindRegistry::notify_scope_dirty(scope, cx);
            }
        });
        if !self.entries.contains_key(&key) {
            while self.entries.len() >= MAX_FIND_PARSE_CACHE {
                let Some(evict) = self.order.pop_front() else {
                    break;
                };
                self.entries.remove(&evict);
            }
            self.order.push_back(key.clone());
        }
        self.entries.insert(
            key,
            CachedFindSegment {
                source_hash,
                state: state.clone(),
                _sub: sub,
            },
        );
        state
    }

    /// Counts Find matches across an unmounted `ItemContent::Text` item by running the exact
    /// same Mermaid split + `preprocess_chat_markdown` + `TextViewState::markdown` pipeline as
    /// rendered items. Returns `(seg_idx, match_count)` pairs.
    pub fn count_unmounted_markdown_matches(
        &mut self,
        item_id: &str,
        raw_text: &str,
        needle_lower: &str,
        scope: SelectionScope,
        cx: &mut App,
    ) -> Vec<(usize, usize)> {
        if needle_lower.is_empty() || raw_text.is_empty() {
            return Vec::new();
        }
        if raw_text.contains("```") || raw_text.contains("<svg") {
            let segs = split_mermaid_blocks(raw_text);
            if has_mermaid_blocks(&segs) {
                let mut out = Vec::new();
                for (seg_idx, seg) in segs.into_iter().enumerate() {
                    if let MarkdownSegment::Prose(prose) = seg
                        && !prose.trim().is_empty()
                    {
                        let tv = self.get_or_parse(item_id, seg_idx, &prose, scope, cx);
                        let count = count_text_view_find_matches(&tv, needle_lower, cx);
                        if count > 0 {
                            out.push((seg_idx, count));
                        }
                    }
                }
                return out;
            }
        }
        let tv = self.get_or_parse(item_id, 0, raw_text, scope, cx);
        let count = count_text_view_find_matches(&tv, needle_lower, cx);
        if count > 0 {
            vec![(0, count)]
        } else {
            Vec::new()
        }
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
